# Turnip: the web framework

Status: Stage 3 (issue #664; decisions: #685). `turnip` is an official package (`use turnip`) built on `http`
(`spec/http-server.md`). Rule IDs are TN1-TN24. The language is Carrot, the UI framework is Radish, the web framework is
Turnip.

Goals, in order when they conflict: safe defaults, little boilerplate, speed, configurability.

## TN1. Two ways to write a route, one mechanism (decision, #685)

**Controllers** are the main form. Routes are annotated methods; `struct X : Controller` implements the interface by
reflection (`spec/reflection.md`, RFL23-RFL25). There is no macro, no build script, and no generated file.

```
use turnip.{App, Controller, Error, Json, get, post, routes, status}

#[routes("/users")]
struct Users : Controller {
    repo: Shared<UserRepo>,
}

Users {
    /// Fetch one user.
    #[get("/:id")]
    fn show(&self, id: u64): Result<Json<User>, Error> {
        Result.Ok(Json(self.repo.get().find(id)?))
    }

    #[post("/"), status(201)]
    fn create(&self, body: Json<NewUser>): Result<Json<User>, Error> { ... }
}

fn main(): Result<()> {
    App.new().provide(UserRepo.open()?).controller<Users>().run()
}
```

**Functions** register without annotations: `app.get("/health", health)`, for a function or closure of any arity
(RFL26). Both forms use the same extractors, the same responses, and the same layers. A registration takes the `App` and
gives it back, so calls chain: `App.new().get("/a", a).post("/b", b)`. A closure parameter has no usable name in the
path, so the `FromParam` parameters of a function take the path's parameters in order (the first takes the first), and
a further one is refused when the app is built unless it is an `Option` (read a query with `Query<T>`).
A closure cannot return a view (E0171): write `|| { "hi".to_string() }`.

A route method takes `&self`, is not `priv` and not generic, and has one route annotation. Breaking one of these is a
compile-time error that names the method and its path. A doc comment above the annotations is the doc comment of the
method, but reflection does not yet give it (`MethodInfo.doc` is `None` when an annotation follows the comment).

- Annotations are lowercase (`get`, `post`, `put`, `patch`, `delete`, `head`, `options`, `route(method:, path:)`,
  `routes`), since they read as directives and do not collide with the types `Json`, `Path`, `Query`.
- Paths are written `/users/:id` and `/files/*rest`, as in `http.Router`. `{id}` is not used, because `{` starts an
  interpolation in every Carrot string literal.

## TN2. What is checked when (decision, #685)

| Checked while compiling (`const assert`, bounds) | Checked when the app is built (`App.build`, before listening) |
| --- | --- |
| a path that does not parse; a `:name` with no parameter of that name; a `#[path]` parameter not in the path | two routes with the same method and shape |
| a parameter whose type is not an extractor; a return type that is not a response | a dependency nobody provides (names the type and who asked for it) |
| more than one body extractor in a handler | a cycle of dependencies |
| annotation arguments (`E0214`, `E0237`) | configuration that does not parse or validate |

Every build-time problem is reported at once, not only the first. Nothing on this list can become a 500 at run time.

## TN3. Handler parameters

The parameter's annotation decides; without one, its name and type do:

1. A name that is in the route's path is a path parameter; its type implements `FromParam` (integers, floats, `bool`,
   `char`, `String`, `uuid.Uuid`, a user type) or is `str`, a view into the request. A value that does not parse is 404.
   `str` is only for path parameters; anywhere else it is a compile-time error.
2. A type that implements `FromRequest` extracts itself: `Json<T>`, `Form<T>`, `Query<T>`, `Path<T>`, `http.Headers`,
   `Cookies`, `Multipart`, `Bytes`, `Text`, `State<T>`, `Option<E>`, and `Result<E, Error>` to handle the rejection.
   `Session`, `Flash`, and `Auth<U>` are added by TN11-TN13 through the same interface. The request is `&Request`.
3. A `Shared<T>` is resolved from the container (TN7).
4. Any other type that implements `FromParam` is a query parameter. `Option<T>` makes it optional; a missing one
   without `Option` is 400.

`#[path("x")]`, `#[query("x")]`, `#[header("x-y")]`, and `#[cookie("x")]` choose the source or rename it. User types join
by implementing `FromRequest` or `FromParam`. A handler takes at most one parameter that consumes the body (`Json`,
`Form`, `Multipart`, `Bytes`, `Text`). `Option<E>` is `None` only when the value is absent; a value that is present and
wrong is still an error. A wrong `Content-Type` is 415 and malformed JSON is 400 with the line and column. An absent
`Option` or `List` field of a `Query<T>` or `Form<T>` is `None` or empty.

## TN4. Request and response

`Request` owns the parsed head and body (a streamed body is read on demand). Reads give views into it (`path()`, `header(name): Option<str>`, `param(name)`), so
a route that reads no header copies none. `Response` has a status, headers, and a body that is empty, bytes, static bytes,
a stream, or an upgrade.

A handler returns `()` (204), a type implementing `IntoResponse` (`Response`, `String`, `Status`, `Json<T>`, `Html`,
`Redirect`, `Stream`, `Bytes`, `Negotiated<T>`, `turnip.Error`, and later `File`, `Sse`, `View`), `(Status, T)`, `Option<T>` (`None` is 404), and `Result<T, E>` for `E: IntoError`. `Negotiated<T>`
answers JSON when `Accept` allows it, else 406. Another format is added by implementing `IntoResponse` for its own type.

## TN5. Errors

`Error` carries a status, a stable `code`, a title, a detail, field errors, and a private cause. It is rendered as RFC 9457
Problem Details (`application/problem+json`), or as an HTML page when the client prefers HTML. The cause of a 5xx is
logged with the request ID and shown only in the `dev` profile. `?` converts `http.HttpError`, `DbError`, `IoError`,
`json` errors, and `AnyError` (500). Users map their own with `IntoError`, or for the whole app with `App.on_error`.
A handler that panics ends the process: a panic in any task stops the program (`spec/tasks.md`, TK8), and turnip cannot
contain it. Return an `Error` for every failure that a request can cause, and run the server under a supervisor
(systemd, a container restart policy, or a process manager) that starts it again.

## TN6. Router

A compressed radix tree per method, built once and read-only afterwards. Static beats parameter beats wildcard, whatever
the order of registration. Matching allocates nothing: parameters are offsets into the path. HEAD falls back to GET,
OPTIONS is answered with `Allow`, a known path with another method is 405 with `Allow`. `group(prefix, |g| ...)`, `mount`,
nested routers, per-group layers, named routes, `url_for(name, params)`, host routing, trailing-slash policy
(`strict`, `redirect`, `ignore`; the key `router.trailing_slash`), and a fallback. A parameter is percent-decoded, and
an encoded `/` (`%2F`) stays encoded, so it never splits a segment.

## TN7. Dependency injection

The container maps a type to one shared value. `App.provide(value)` registers a value (`provide<any I>(value)` registers
it as an interface), `App.service<T>()` a `struct T : Service` whose fields are resolved by reflection, `App.factory(|r| ...)`
anything else. A field or parameter `Shared<T>` is resolved by type; `#[value("mail.from")]` fields come from the
configuration, and `struct X : Settings` with `#[settings("mail")]` binds a whole section. Everything is constructed in
`App.build`, so a request never looks anything up in the container by name. Request-scoped values go in
`req.extensions()`, typed by their type. There is no global mutable state.

## TN8. Layers

```
interface Layer { fn handle(&self, req: &mut Request, next: &Next): Response }
```

Layers wrap the app, a group, a controller, or one method: `App.layer(x)`, `#[layer(RequireAdmin)]` (a type; constructed
by the container; `#[layer(A, second: B, third: C)]` names up to three). The order is outside in, app to method, and a
layer passes the request on with `next.run(req)`. Declarative forms: `#[timeout(ms: 500)]`,
`#[rate_limit(limit: 60, per_seconds: 60)]`, `#[body_limit(bytes: ...)]`, `#[cache(seconds: 30)]`, `#[cors]`,
`#[roles("admin")]`, `#[can("posts.edit")]`, `#[public]`. An annotation on the method overrides its controller's.
A route without layers pays nothing for them.

## TN9. Built-in layers (#691)

`RequestId`, `Trace` (`log`), `Metrics` (`metrics`), `Timeout`, `BodyLimit`, `ConcurrencyLimit`, `Cors`, `Compress` (gzip,
zstd, br), `Decompress`, `SecurityHeaders`, `RateLimit`, `ETag`, `CacheFor`, `TrustedProxies`, `CatchErrors`, plus
`Csrf`, `SessionLayer`, and `Authenticate` (TN11, TN12).

`App.new()` installs `RequestId`, `Trace` (not in the `test` profile), `SecurityHeaders`, and `CatchErrors`; `App.bare()`
installs none. The body limit is not a layer of the default set: the server's `server.max_body_bytes` (1 MiB) holds for
both, `#[body_limit]` changes it for a route, and `BodyLimit` adds a stricter one.

- `X-Forwarded-*` and `Forwarded` are read right to left and only when the peer is in `server.trusted_proxies`; an incoming
  `X-Request-Id` is kept only from such a peer and only if it is 8 to 128 characters of `[A-Za-z0-9-_.]`.
- `Trace` reads and writes W3C `traceparent`, and logs one line per request (method, route pattern, status, time, request
  id, trace id, address; never the path, query, or headers) through a non-blocking sink, so workers do not queue on it. A
  full queue drops lines.
- `Metrics` labels by route pattern (`unmatched` otherwise) and normalises the method; `/metrics` serves the text format.
- `Timeout` cannot stop a task, since tasks are cooperative. The handler gets a `Deadline` to check, and an answer that is
  late is replaced by 503. What the handler already did stays done.
- `Cors` refuses `*` together with credentials when it is built, answers preflights (the route's `#[cors]` too), and adds
  `Vary: Origin`.
- `Compress` picks by `Accept-Encoding` q-values and skips small, already encoded, `no-transform`, and streamed answers
  (so a stream, SSE included, is never held back). It adds `Vary` and weakens a strong `ETag`.
- `Decompress` limits the expanded size (413). It reads buffered bodies; a streamed body with a coding is 415.
- `SecurityHeaders` sends `nosniff`, `X-Frame-Options`, `Referrer-Policy`, a CSP, and HSTS only on https. The default CSP
  blocks inline scripts and styles; `script_nonce()` adds a per-request `CspNonce`.
- `RateLimit` is GCRA, by address, user, or header. The memory store is sharded and bounded, and the Redis store runs one
  script. A store that fails refuses the request (503) unless `fail_open`. It sends `RateLimit-*` and `Retry-After`.
- `ETag` answers `If-None-Match` with 304 and a failed `If-Match` with 412 on `GET` and `HEAD`; `check_preconditions` is
  for writes. `#[cache]` only sets `Cache-Control` (`private` unless `public: true`); there is no server-side cache.
- `CatchErrors` gives a bare error status the problem body. It cannot catch a panic.

## TN10. Validation (#688)

`struct X : Deserialize, Validate` with field annotations, all `on field`: `length(min:, max:)` (characters),
`range(min:, max:)` (the bounds are `f64` literals, `1.0`), `email`, `url` (`http` or `https` with a host),
`pattern("regex")`, `one_of("a,b")` (comma separated), `required` (an `Option` that must be there), `not_blank`,
`items(min:, max:)` (a list, set, or map), `nested`, `matches_field("other")`, `check(fn(str): Result<(), String>)`, and
`check_number(fn(f64): Result<(), String>)`. Nested structs, `Option`s, lists, maps, and `Shared` values that have
rules are checked without `nested`, which only asserts that there is something to check. Rules across fields are
`X : Validate { fn rules(&self, violations: &mut Violations) { .. } }` in place of `Validate` in the struct's list; the
annotations still apply. A validated field is not `priv`. A mistake in an annotation (a rule for another type, an unknown
field, bounds in the wrong order, a pattern that is not a regular expression) is a compile-time error that names the
type and the field, reported once the struct is used by a handler. Each pattern is compiled once, in `App.build`.

`Json<T>`, `Form<T>`, and `Query<T>` validate a `T : Validate` before the handler runs. The answer is 422 with every
violation (at most 1000), each with a JSON pointer in the names on the wire (serialization renames apply), a code, and a
message. Messages are English; with `app.provide(ValidationMessages.new(catalog))` they are looked up in the `i18n`
catalog for the request's `Accept-Language` under `validation-<code>` (`-min` and `-max` for bounds). An absent
`Option` member of a JSON body is `None`.

## TN11. Cookies, sessions, CSRF (#692)

`Cookies` reads and `Cookie` writes, with `Partitioned` and the `__Host-` and `__Secure-` prefixes, which force their
attributes. `CookieKeys` signs (HMAC-SHA-256) or seals (XChaCha20-Poly1305) a value bound to the cookie's name, and
rotates with `previous`.

`SessionLayer` gives handlers a lazy `Session`: a request that does not touch it costs no store access and sets no cookie.
Stores: `MemorySessionStore` (bounded), `CookieSessionStore`, `RedisSessionStore`, `SqlSessionStore` (`db`). The cookie is
`__Host-session`, `HttpOnly`, `Secure` (unless `SessionConfig` turns it off), `SameSite=Lax`, with a 256-bit random
ID that stores keep only hashed. Idle and absolute expiry; `rotate`, `destroy`, `flash`.

Requests of one session at the same time each save only the keys they changed, so changes to different keys all stay and
the later save wins for the same key. A destroyed session is not revived. A `CookieSessionStore` holds nothing, so it
cannot revoke a cookie that was copied: it is good until it expires.

CSRF: an unsafe method with a session cookie needs the session's token (`X-CSRF-Token` or the `_csrf` field) and must not
come from another site (`Origin`, `Sec-Fetch-Site`). `Csrf` is the signed double-submit form for applications without
sessions. `#[csrf_exempt]` opens a route; `csrf_field(req)` writes the hidden input.

## TN12. Authentication and authorization (#693)

`Authenticate` runs `Guard`s: `SessionGuard`, `BearerGuard` (JWT with an algorithm allow-list, `exp`, `nbf`, `iss`, `aud`,
and keys given or from a cached JWKS), `BasicGuard`, `ApiKeyGuard`. `Auth<U>` extracts the user or answers 401 with the
guards' `WWW-Authenticate`; `Option<Auth<U>>` allows none. `#[authenticated]`, `#[roles]`, `#[can]` (403), and `#[public]`
go on methods and controllers, and a method's replace its controller's. `Gate` names permission rules;
`who.authorize(resource, policy)` checks one resource.

`login` rotates the session and `logout` destroys it. `OAuthLogin` does the OIDC code flow with state (used once), nonce,
PKCE, and a return path that must be this application's. `PasswordHasher` hashes with `crypto.password` (Argon2id) on an
operating-system thread, at most a few at once, and says when to rehash. `RememberTokens` (selector and validator, only
the hash kept, used once), `LoginThrottle`, `sign_url`/`verify_url`, and `issue_token`/`verify_token` (password reset,
e-mail verification) complete the set. Secrets are compared in constant time.

## TN13. Pages and files (#694)

`View("users/show", ctx)` renders `template` with layouts and auto-escaping, reloading in `dev` and embedded in `release`.
`StaticFiles.dir(path)` and `.embedded(...)`: `Range`, `ETag`, `Last-Modified`, conditional requests, immutable caching for
hashed names, precompressed siblings, SPA fallback, dotfiles refused, and no path outside the root (symbolic links
included). `Flash` carries messages to the next request.

## TN14. Real time (#695)

`WebSocketUpgrade` upgrades and runs a handler in its own task with separate send and receive halves; the `Origin` is
checked. `Sse` streams events from a channel or iterator with keep-alives and `Last-Event-ID`. `Hub<T>` is a broadcast with
rooms, bounded queues, and a policy for slow receivers.

## TN15. OpenAPI (#696)

`App.openapi(info)` serves an OpenAPI 3.1 document built from the routes, rendered once in `App.build`: paths
(`:id` is `{id}`), path, query, header, and cookie parameters, request bodies, responses, Problem Details errors,
component schemas by reflection (serialization renames, enums as the serializer writes them, recursion through `$ref`),
validation rules as schema keywords, and security (`ApiInfo.secured_by`). The summary and description are the method's
doc comment; `#[summary]`, `#[api_tag]` (`#[tag]` is the serialization annotation), `#[deprecated]`, `#[hidden]`, and
`#[returns(status:, description:)]`, written once for each further answer, adjust it. Types have no description, since
reflection gives no doc comment of a type. Routes of one host only are left out. `/docs` serves a self-contained page
(no outside resources, light and dark, search, a request form). `ApiInfo.at(path, docs)` moves or removes them.

## TN16. Testing (#697)

`TestClient.new(app)` sends requests through the app with no socket: builders for JSON, forms, multipart, cookies, and
a bearer token; a cookie jar; assertions that print the response when they fail; `app.replace<T>(fake)` for the
container; `httpmock` for outbound calls. `acting_as(user)` signs every request in (TN12); the WebSocket and SSE helpers come with TN14.

## TN17. Configuration

`App` reads, later wins: defaults, `turnip.toml`, `turnip.<profile>.toml`, `.env`, `TURNIP_*` environment variables, and
code (`App.set(key, value)`). The variable for `server.port` is `TURNIP_SERVER__PORT`. Profiles are `dev`, `test`,
`release`: `App.profile`, else `TURNIP_PROFILE`, else `app.profile`, else `dev`. The keys of the core are
`server.host`, `server.port`, `server.max_body_bytes`, `server.max_connections`, `server.max_requests_per_connection`,
`server.header_timeout_ms`, `server.idle_timeout_ms`, `server.write_timeout_ms`, `server.body_timeout_ms`,
`server.drain_timeout_ms`, `server.tls.cert`, `server.tls.key`, `router.trailing_slash`, `multipart.max_part_bytes`,
`multipart.max_memory_bytes`, `multipart.max_parts`, and `health.enabled`. A setting that does not parse is a build
error.

## TN18. Operations

Graceful shutdown on SIGINT/SIGTERM (and Ctrl+C on Windows) with a drain deadline; `/health/live` and `/health/ready` with
registered checks; `/metrics` when enabled; startup and shutdown hooks; TLS from the configuration; HTTP/2 when `http`
serves it.

## TN19. Background work

`#[scheduled(cron: "...")]` and `#[scheduled(every_seconds: 60)]` methods of a service (`cron`), no overlap by default.
`struct J : Job, Serialize, Deserialize` with `Queue.push`, delays, retries with backoff, and a failed-job store (memory, SQL,
Redis). `#[on_event]` methods and `Events.emit`. `Cache` (memory, Redis) with `remember(key, ttl, f)`, one loader per key.
`Mailer` over `email` with templates.

## TN20. Data

Turnip has no ORM. `Pool` from `db` is provided to the container, migrations run through the CLI or `App.migrate`,
`#[transactional]` runs a method in a transaction that commits on success, and `Page<T>` with `PageQuery` handles
pagination, including its `Link` headers.

## TN21. Command line

The `turnip` binary (`packages/turnip-cli`): `new` (api, web, minimal), `dev` (rebuild and restart), `routes`, `openapi`,
`make controller|service|job|migration|layer`, `migrate`, `build`. `routes` and `openapi` ask the built app, so they
show what it really serves.

## TN22. Performance

Measured by `packages/turnip/benches` and an end-to-end load test, against `http` alone and against servers in other
languages on the same machine, with the commands and the raw numbers recorded. Rules: no lock and no allocation per
request in the router; no layer cost for a route without layers; headers written once into a reused buffer; pipelined
responses written together; the `Date` header formatted once a second. Turnip's own cost over a bare `http` handler for a
static route has a budget of 10% throughput, checked by a benchmark.

## TN23. Modules

`packages/turnip/src/`. The core: `turnip.ct` (root), `app`, `app_state`, `dispatch`, `router`, `radix`, `pattern`,
`controller`, `handlers`, `annotations`, `route_meta`, `extract`, `params`, `forms`, `multipart`, `request`, `response`,
`errors`, `statuses`, `cookies`, `container`, `typemap`, `layers`, `shapes`, `shapes_names`, `validate`,
`validate_annotations`, `validate_engine`, `validate_messages`, `validate_absent`, `openapi`, `openapi_schema`,
`docs_ui`, `appconfig`, `signals`,
`testing`. Module names avoid the names of annotations and items (`layers` and not `layer`, `route_meta` and not
`route`). Later modules: `layers/*`, `session/*`, `csrf`, `auth/*`, `view`, `static_files`, `flash`, `ws`, `sse`, `hub`,
`schedule`, `jobs`, `events`, `cache`, `mail`, `paging`. Files stay below about 600 lines.

## TN24. Security posture

The defaults follow the OWASP ASVS where it applies. Every rejection has a test. Turnip is part of an experimental
language and is not a security claim.
