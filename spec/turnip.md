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

A query string and a form carry more than a handler reads, so a name `Query<T>` or `Form<T>` has no field (or `#[alias]`)
for is left out; `#[deny_unknown_fields]` on `T` refuses it instead. A JSON body refuses an unknown member (400), as
`spec/serialization.md` SER6 says, unless the setting `json.ignore_unknown_fields` is `true`, which leaves out the
unknown members of structs at any depth (`#[deny_unknown_fields]` still refuses them).

A form or a query string may have at most `forms.max_pairs` (1000) pairs; a form over it is 413 and a query string 400.
Keys are indexed, so reading them takes time linear in their number.

## TN4. Request and response

`Request` owns the parsed head and body (a streamed body is read on demand). Reads give views into it (`path()`, `header(name): Option<str>`, `param(name)`), so
a route that reads no header copies none. `Response` has a status, headers, and a body that is empty, bytes, static bytes,
a stream, or an upgrade.

A handler returns `()` (204), a type implementing `IntoResponse` (`Response`, `String`, `Status`, `Json<T>`, `Html`,
`Redirect`, `Stream`, `Bytes`, `Negotiated<T>`, `turnip.Error`, `FileResponse`, `Sse`, `ViewResponse`, and `Reply<R>`,
which `Json(x).status(s).header(n, v)` makes and which keeps `R`'s schema), `(Status, T)`, `Option<T>` (`None` is 404), and `Result<T, E>` for `E: IntoError`. `Negotiated<T>`
answers JSON when `Accept` allows it, else 406. Another format is added by implementing `IntoResponse` for its own type.

## TN5. Errors

`Error` carries a status, a stable `code`, a title, a detail, field errors, and a private cause. It is rendered as RFC 9457
Problem Details (`application/problem+json`), or as an HTML page when the client prefers HTML. The cause of a 5xx is
logged with the request ID and shown only in the `dev` profile (never the default of a release build, TN17). `?` converts `http.HttpError`, `DbError`, `IoError`,
`json` errors, and `AnyError` (500). Users map their own with `IntoError`, or for the whole app with `App.on_error`,
whose hook answers a `Response`, or an `Option<Response>` whose `None` keeps the usual answer. `App.login_redirect(path)`
answers a 401 to a request that prefers HTML with a 303 to `path`, unless the hook answered.
A handler that panics ends the process: a panic in any task stops the program (`spec/tasks.md`, TK8), and turnip cannot
contain it. The restart-only decision (#2016) leaves TK8 unchanged. `turnip serve ./app` runs the built executable
in one child, reaps and restarts it after an unsuccessful exit, and stops on a clean exit or on shutdown. Successive
failures back off from 100 ms to 5 s; 30 s of uptime resets the delay. All in-flight connections and in-memory state
belong to the failed child and are lost; no 500 or replay is promised. The default RequestId layer labels a task panic
with the current request ID (not the last request seen by that worker thread). Return `Error` for recoverable failures.

## TN6. Router

A compressed radix tree per method, built once and read-only afterwards. Static beats parameter beats wildcard, whatever
the order of registration. Matching allocates nothing: parameters are offsets into the path. HEAD falls back to GET,
OPTIONS is answered with `Allow`, a known path with another method is 405 with `Allow`. `group(prefix, |g| ...)`, `mount`,
nested routers, per-group layers, named routes, `url_for(name, params)`, host routing, trailing-slash policy
(`strict`, `redirect`, `ignore`; the key `router.trailing_slash`), and a fallback. A parameter is percent-decoded, and
an encoded `/` (`%2F`) stays encoded, so it never splits a segment.

A controller's route is named `<controller>.<method>`: the type's name in lower case without its module and a
`Controller` ending, so `Posts.show` and `PostsController.show` are `posts.show`. `#[route_name("...")]` on the type
replaces the first part and on a method the whole name. Two routes with one name stop the application at start-up, and
so does a template that calls `url_for` with a literal name no route has. A handler looks a name up with
`req.path_to(name, params)`, an `Error` (500) naming the route when there is none, or `req.url_for`, an `Option`.

## TN7. Dependency injection

The container maps a type to one shared value. `App.provide(value)` registers a value (`provide<any I>(value)` registers
it as an interface), `App.service<T>()` a `struct T : Service` whose fields are resolved by reflection, `App.factory(|r| ...)`
anything else. A field or parameter `Shared<T>` is resolved by type; `#[value("mail.from")]` fields come from the
configuration, and `struct X : Settings` with `#[settings("mail")]` binds a whole section. A missing key stops the build
with the key, the profile, the files, and the variable it was looked for in. Everything is constructed in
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
`#[roles("admin")]`, `#[can("posts.edit")]`, `#[public]`. A controller's `#[layer]` types run outside every declarative annotation layer, the controller's and the method's, and a method's `#[layer]` inside them. An annotation on the method overrides its controller's.
A route without layers pays nothing for them.

## TN9. Built-in layers (#691)

`RequestId`, `Trace` (`log`), `Metrics` (`metrics`), `Timeout`, `BodyLimit`, `ConcurrencyLimit`, `Cors`, `Compress` (gzip,
zstd, br), `Decompress`, `SecurityHeaders`, `RateLimit`, `ETag`, `CacheFor`, `TrustedProxies`, `CatchErrors`, plus
`Csrf`, `SessionLayer`, and `Authenticate` (TN11, TN12).

`App.new()` installs `RequestId`, `Trace` (not in the `test` profile), `SecurityHeaders`, and `CatchErrors`; `App.bare()`
installs none. The body limit is not a layer of the default set: the server's `server.max_body_bytes` (1 MiB) holds for
both, `#[body_limit]` changes it for a route, and `BodyLimit` adds a stricter one.

- Forwarding headers are read right to left and only when the peer is in `server.trusted_proxies`. Exactly one family is
  believed: `X-Forwarded-For`, `-Proto`, and `-Host`, or `Forwarded` when `server.forwarded_headers` is `forwarded`
  (`TrustedProxies.read_forwarded`). The other is ignored, since a client can send whichever the proxy does not set. The
  scheme is believed unless `server.trust_forwarded_proto` is `false` (forging it changes only the forger's own request).
  The host is not, unless `server.trust_forwarded_host` is `true`, since a forged one can end up in a link sent to
  somebody else; with it off, the proxy must pass the client's `Host` on. An
  IPv4 address a dual-stack socket reports as `::ffff:a.b.c.d` counts as, and is given as, `a.b.c.d`. An
  incoming `X-Request-Id` is kept only from such a peer and only if it is 8 to 128 characters of `[A-Za-z0-9-_.]`.
- `Trace` reads and writes W3C `traceparent`, and logs one line per request (method, route pattern, status, time, request
  id, trace id, address; never the path, query, or headers) through a non-blocking sink, so workers do not queue on it. A
  full queue drops lines.
- `Metrics` labels by route pattern (`unmatched` otherwise) and normalises the method; `/metrics` serves the text format.
- `Timeout` installs the innermost monotonic wait budget (#2017). Socket reads/writes, timer waits, channel receives and
  waiting for a pooled connection use at most the remaining budget, including those reached from SQL, HTTP or cache calls.
  A late response is 503. `Deadline.sleep(d)?` and `Deadline.receive(&ch)?` return ordinary errors. A CPU-only handler
  still checks `Deadline.check()?`; work already committed is not undone. A partially read database stream is discarded,
  not returned to the pool. Open database transactions roll back (on disconnect for a broken stream). Losing the client
  alone is not a cancellation signal: HTTP/1 clients may half-close writes while waiting for an answer.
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
A session is stored only once something is in it. Stores: `MemorySessionStore` (bounded; when full, sessions nobody is signed in to are dropped before signed-in ones), `CookieSessionStore`, `RedisSessionStore`, `SqlSessionStore` (`db`). The cookie is
`__Host-session`, `HttpOnly`, `Secure` (unless `SessionConfig` turns it off), `SameSite=Lax`, with a 256-bit random
ID that stores keep only hashed. Idle and absolute expiry; `rotate`, `destroy`, `flash`.

Requests of one session at the same time each save only the keys they changed, so changes to different keys all stay and
the later save wins for the same key. A destroyed session is not revived. A `CookieSessionStore` holds nothing, so it
cannot revoke a cookie that was copied: it is good until it expires.

CSRF: an unsafe method with a session cookie needs the session's token (`X-CSRF-Token` or the `_csrf` field) and must not
come from another site (`Origin`, `Sec-Fetch-Site`; an `http://` origin is another site to an `https` request). A
session store that cannot be read is 503, before the handler. Without the header, a `multipart/form-data` body is read and parsed
whole, within the multipart limits, before the handler runs, and the `Multipart` extractor takes those parts; a route
that streams the body another way can only be checked by the header. `Csrf` is the signed double-submit form for applications without
sessions. `#[csrf_exempt]` opens a route; `csrf_field(req)` writes the hidden input.

## TN12. Authentication and authorization (#693)

`Authenticate` runs `Guard`s: `SessionGuard`, `BearerGuard` (JWT with an algorithm allow-list, `exp`, `nbf`, `iss`, `aud`,
and keys given or from a cached JWKS), `BasicGuard`, `ApiKeyGuard`. `Auth<U>` extracts the user or answers 401 with the
guards' `WWW-Authenticate`; `Option<Auth<U>>` allows none. `#[authenticated]`, `#[roles]`, `#[can]` (403), and `#[public]`
go on methods and controllers, and a method's replace its controller's. `Gate` names permission rules;
`who.authorize(resource, policy)` checks one resource.

`LoginThrottle.attempt(req, name)` counts a try, atomically and before the password is checked, per name and client
address (an IPv6 /64) and refuses past the limit, so strangers cannot lock an account. A much higher count per name
alone only delays each try. `succeeded(req, name)` clears the first; the table holds at most 10000 keys.

`login` rotates the session and `logout` destroys it. `OAuthLogin` does the OIDC code flow with state (used once), nonce,
PKCE, and a return path that must be this application's. `PasswordHasher` hashes with `crypto.password` (Argon2id) on an
operating-system thread, at most a few at once, and says when to rehash. `RememberTokens` (selector and validator, only
the hash kept, used once), `LoginThrottle`, `sign_url`/`verify_url`, and `issue_token`/`verify_token` (password reset,
e-mail verification) complete the set. Secrets are compared in constant time.

## TN13. Pages and files (#694)

`View("users/show", data)` renders the template `users/show.html` of `App.views(Views.dir(..))` or `Views.embedded()`, with
layouts, partials, and auto-escaping. Templates are checked when the app is built (a missing or broken one is an error with
file and line), compiled once, and in the `dev` profile read again when a file changes. A page also reads `request`,
`csrf_field`, `csrf_token`, `nonce`, `user`, `flash`, `errors`, `old`, the values of `Views.share`, and calls
`url_for(route, name, value, ...)` and `asset(file)`; the view's own data wins. A member of `old` or `errors` that is
not there, as on a form nobody has sent, reads as empty, so `old.title` and `{% if errors.title %}` need no guard (`is
defined` and `default` still see it as missing). An htmx request (`HX-Request`, neither
boosted nor restoring history) gets only the block `ViewResponse.partial` names.

`StaticFiles.dir(path)` and `.embedded()`, registered with `App.assets(prefix, files)` or `App.spa(files)`: single and
multiple `Range`s (at most 16; overlapping ones beyond the size give the whole file), `If-Range`, `ETag`,
`Last-Modified`, conditional requests, immutable caching for `?v=` URLs (from `url_of`) and, only after `hashed_names()`, for names a bundler gave a content hash (a date is not one), precompressed `.br`, `.zst`, and
`.gz` siblings by q-value, index files, and a fallback page. A dot file, a Windows device name, a name with `:`, `\`, a
trailing dot or space, and any path that resolves outside the root (symbolic links included) are not found. Files over
64 KiB are streamed. Smaller files of a directory are kept in memory, `cache_bytes` in all (32 MiB by default, 0 for
none), the least recently used dropped first; one is served without asking the disk for `revalidate_after` (1 s), and then
checked by size and modification time (whole seconds), together with its siblings. Only a file spelled in the request as
on disk is kept, and nothing that was not found. `Download.file`/`bytes` answers as an attachment with an RFC 6266 `Content-Disposition`.

`Flash` keeps messages, field errors, and old input (never passwords, secrets, tokens, or the CSRF field) in the session
for the next request. `Redirect.back(req)` follows the `Referer` only when it is a path or a URL of the request's host.

## TN14. Real time (#695)

`ws: WebSocketUpgrade` with `on_upgrade` runs a handler in the connection's own task, with separate send and receive
halves (`Socket.split`). The `Origin` must be the request's host or an allowed one (a request without it is accepted);
subprotocols, a message limit (1 MiB), pings (30 s), and an idle timeout (90 s) are set on the upgrade, and a server that
shuts down closes with 1001. `Sse.channel`, `.iter`, and `.spawn(state, run)` stream events with keep-alive comments; a
client that leaves ends a producer at its next send. `LastEventId` reads where to resume. `Hub<T>` is a broadcast with
rooms, bounded queues, and `SlowPolicy` (drop oldest, drop newest, disconnect). `member.relay(socket, on_text)` connects
a `Hub<String>` member to a WebSocket until the client leaves, waiting on neither side by polling. A member the hub removes
(`close_room`, `SlowPolicy.Disconnect`) has its socket closed with 1008: `relay` passes on nothing the client sends from
then on, a socket that has been closed drops further messages and ends within a second, and `member.recv` returns `None`,
which ends a producer feeding a stream. A handler that runs its own loop instead of `relay` closes its socket when
`member.recv` returns `None`. `Broadcaster` fans out between servers;
`RedisBroadcaster` does it over Redis pub/sub.

## TN15. OpenAPI (#696)

`App.openapi(info)` serves an OpenAPI 3.1 document built from the routes, rendered once in `App.build`: paths
(`:id` is `{id}`), path, query, header, and cookie parameters, request bodies, responses, Problem Details errors,
component schemas by reflection (serialization renames, enums as the serializer writes them, recursion through `$ref`),
validation rules as schema keywords, and security (`ApiInfo.secured_by`). The summary and description are the method's
doc comment; `#[summary]`, `#[api_tag]` (`#[tag]` is the serialization annotation), `#[deprecated]`, `#[hidden]`, and
`#[returns(status:, description:)]`, written once for each further answer, adjust it. Types have no description, since
reflection gives no doc comment of a type. Routes of one host only are left out. `/docs` serves a self-contained page
(no outside resources, light and dark, search, a request form). `ApiInfo.at(path, docs)` moves or removes them.
`turnip openapi --check <file>` fails with the difference when the committed file is not the document the application
serves.

## TN16. Testing (#697)

`TestClient.new(app)` sends requests through the app with no socket: builders for JSON, forms, multipart, cookies, and
a bearer token; a cookie jar; `client.csrf()`, a token the application's session or `Csrf` layer accepts; assertions that print the response when they fail; `app.replace<T>(fake)` for the
container; `httpmock` for outbound calls. `acting_as(user)` signs every request in (TN12); `TestRequest.websocket()` and `.events()` drive TN14 without a socket.

## TN17. Configuration

`App` reads, later wins: defaults, `turnip.toml`, `turnip.<profile>.toml`, `.env`, `TURNIP_*` environment variables, and
code (`App.set(key, value)`). `App.default_setting(key, value)` gives a value in code that all of these override. The variable for `server.port` is `TURNIP_SERVER__PORT`. Profiles are `dev`, `test`,
`release`: `App.profile`, else `TURNIP_PROFILE`, else `app.profile`, else the build decides: `dev` when the program is
compiled with debug assertions (`std.build.debug`: `carrot run`, `build`, and `test`), `release` otherwise
(`--release`, `bench`, and custom profiles without debug assertions). The keys of the core are
`server.host` (an IPv4 address or a name), `server.port`, `server.max_body_bytes`, `server.max_connections`, `server.max_requests_per_connection`,
`server.header_timeout_ms`, `server.idle_timeout_ms`, `server.write_timeout_ms`, `server.body_timeout_ms`,
`server.drain_timeout_ms`, `server.tls.cert`, `server.tls.key`, `server.http2`, `server.task_stack_bytes`, `server.trusted_proxies`,
`server.forwarded_headers`, `server.trust_forwarded_proto`, `server.trust_forwarded_host`, `forms.max_pairs`, `router.trailing_slash`, `multipart.max_part_bytes`,
`multipart.max_memory_bytes`, `multipart.max_parts`, and `health.enabled`. `json.ignore_unknown_fields` is TN3's. A setting that does not parse is a build
error.

## TN18. Operations

Over TLS the server offers HTTP/2 and HTTP/1.1 by ALPN unless `server.http2` is `false`; without TLS it speaks HTTP/1.1
only, unless `server.http2` is `true`, which serves HTTP/2 to a client that starts with its preface (`h2c` with prior
knowledge). The request limits (header bytes and count, body size, timeouts) hold for both, and
`server.max_requests_per_connection` is also the most streams of one HTTP/2 connection.

The task of a request has a stack of `server.task_stack_bytes` (2 MiB). A JSON body nested deeper than 64 arrays and
objects, or so deep that reading it would take more than half that stack, is 400; the same holds for WebSocket
`recv_json`. Form and query decoding is flat.

Graceful shutdown on SIGINT/SIGTERM (and Ctrl+C on Windows) with a drain deadline; `/health/live` and `/health/ready` with
registered checks (a failing check is named; its message is shown only outside the `release` profile); `/metrics` when enabled; startup and shutdown hooks; TLS from the configuration; HTTP/2 when `http`
serves it.

## TN19. Background work

**Scheduling.** `#[scheduled(cron: "0 3 * * *")]` or `#[scheduled(every_seconds: 60)]` on a public `fn name(&self)` of
a `Service` registered with `App.service`; it returns `()` or a `Result`. Exactly one of the two is given. The cron
text is parsed while compiling (`cron`, five fields or six with seconds first); `zone` (an IANA name, `UTC` by default)
is checked at `App.build`, with the method named. A run still going when the next is due makes that one be skipped
unless `overlap: true`; `jitter_seconds` delays a run at random. An error is logged and counted, never fatal. Shutdown
stops the scheduler and waits for running entries up to `server.drain_timeout_ms`.
A period is measured in monotonic time, so a change of the system's clock does not move it. A cron expression follows
the wall clock of its zone. One that names its hours (`30 2 * * *`) runs a time that the change to summer time skips
once, right after the gap, and a time that the change back repeats once, the first time. One that runs through the hours
(`*` or `*/n`) follows the clock: nothing is added for a skipped hour, both passes of a repeated one run, and a clock
stepped back does not stop it. The scheduler reads the
container's `Clock`, so tests move time and call `run_scheduled`. `scheduler.enabled = false` turns it off.

**Jobs.** A job is a serializable type that also implements `Job`: `struct J : Serialize, Deserialize { .. }` and
`J : Job { fn run(&self, ctx: &JobContext): Result<(), Error> }` (`Job` has a required method, so it cannot be in the
struct's interface list). `App.job<J>()` registers it. `Queue` offers `push`, `push_later`, unique keys, named queues
with their own concurrency, retries with exponential backoff and jitter, a timeout with a visibility lease, and a
failed-job store with `retry` and `forget`. Delivery is **at least once**: a job whose lease runs out, or whose worker
dies, runs again, so `run` must be idempotent. A push is not part of a request's `Tx`. A worker that reserves a kind it has not registered (a rolling deploy) keeps the job, gives
the attempt back, logs it, and tries again after 1 to 60 s, longer the longer it has waited; it is never moved to the
failed jobs, so a kind removed for good stays pending and logged. Stores: memory,
`SqlJobStore` (PostgreSQL and MySQL claim with `FOR UPDATE SKIP LOCKED`, SQLite by compare-and-swap), and
`RedisJobStore` (one Redis node). Workers run in the app unless `jobs.in_app = false`; `App.run_worker()` runs them in
a process of its own.

**Events.** `#[on_event]` on a public `fn name(&self, event: &E)` of a service. `Events.emit(value)` calls every
listener of `E` and returns the first error. `#[on_event(queued: true)]` pushes a job instead, and then `E` implements
`Serialize` and `Deserialize`.

**Cache.** `Cache` over memory (bounded by entries and bytes, TTL, sharded) or Redis 7 (`RedisCache`), with
`remember(key, ttl, f)` running one loader per key in a process, `remember_stale`, and invalidation by tag or prefix.
The callers that waited for a load get its value or its error; the error is not kept, so the next call loads again. A
value loaded while its key was set or invalidated (any tag invalidation counts for every load in progress) is given to
its callers and not kept. This is per process: another process's invalidation in Redis is not seen by a load running
here. A loader cannot be stopped, so one that panics ends the process (TK8) and one that outlives a `Timeout` still
finishes. Stale hits schedule a refresh without making the request wait. After producers stop,
`cache.wait_refreshes()` joins the already registered jobs without holding a lock while a loader runs. Call it
from the shutdown path or a test, not from a loader belonging to the same cache.
`cache.max_entries` and `cache.max_bytes` bound the memory cache. The `#[cache(seconds)]` annotation of TN9 only sets
`Cache-Control`; it stores nothing.

**Mail.** `Mailer` sends an `Email` through an SMTP (`email`), log, or memory transport, renders bodies with
`template`, and `send_later` sends through the queue. `App.mail()` reads `mail.transport` (`smtp`, `log`, `memory`;
memory under test, log in development, required in release), `mail.from`, `mail.host`, `mail.port`, `mail.tls`,
`mail.username`, and `mail.password`.

## TN20. Data

Turnip has no ORM. `App.database<K>(dialect, connect)` provides `Shared<Db>` and `Shared<Pool<K>>` from
`database.url` (`database.max_size`, 10) with the readiness check `database`; `App.migrate` applies migrations when the
application is built.

There is no `#[transactional]`: reflection cannot hand a wrapped method the connection it must use, so SQL written in it
could silently run outside the transaction. A handler takes `tx: Tx` instead. The request's first `Tx` begins the
transaction, every `Tx` of the request shares it.

**Commit rule.** A transaction commits only when the request's final answer is a success: no failure, a status below
400, after every layer, after rendering (a view or a file that cannot be rendered is a failure), after a body failed to
serialize, and after content negotiation (a 406 rolls back). It is the last step before the answer is handed to the
server, so the client gets exactly one of "committed, and the success" or "rolled back, and an error":

- a handler that fails, or answers 400 or above, is rolled back at once. A layer that replaces that answer, even by a
  success, cannot commit its writes; a layer that runs the route again starts a new transaction;
- a `Timeout` decides on the same task, before the commit: an answer it replaced by 503 is rolled back, and if the
  `Deadline` passed after its decision (an outer layer was slow) the commit is not made and the answer is 503;
- a commit that fails rolls back and answers with that error.

Two things are outside the rule. A client that has gone away is not noticed before the commit, so it may never see a
success that was committed (make such writes idempotent). A streamed body is produced after the commit: it cannot use
the `Tx`, and a failure while sending it rolls nothing back.

`PageQuery` (`page`, `per_page`, clamped to `paging.max_per_page`, 100; default `paging.default_per_page`, 20) with
`Page<T>` answers items, total, and `Link` headers. `CursorQuery` with `CursorPage<T>` pages by cursor; the cursor is
encoded, not signed, so a handler validates what it reads from it.

**Files.** `Storage` (`LocalStorage`) puts, gets, deletes, and streams files under a directory. A key is checked, a
path never leaves the directory (links included), writes are atomic, and `url` and `temporary_url` are signed.
`LocalStorage.serve` answers a signed URL as a download, with `Range` and conditional requests as static files have them.

## TN21. Command line

The `turnip` binary (`packages/turnip-cli`): `new` (api, web, minimal), `dev` (rebuild and restart), `serve ./app` (supervise the built executable), `routes`,
`openapi`, `make controller|service|job|migration|layer|test`, `migrate`, `config`, `build`, `key`, `doctor`,
`completions`. `dev` keeps the running program serving until the next build succeeds. `make` never overwrites a file
without `--force`.

`routes`, `openapi`, `config`, and `migrate` ask the built application, so they show what it really serves: the
environment variable `TURNIP_CLI` names the question, and `App.run` answers on standard output and returns without
listening. It is read from the process environment only (not `.env`, settings files, `App.set`, or a request), and
`dev` removes it. `migrate` needs the application to provide `Migrations`. `config` sees environment variables only for
the keys it knows.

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
`schedule`, `schedule_lifecycle`, `jobs`, `jobs_queue`, `jobs_sql`, `jobs_redis`, `events`, `cache_store`, `cache_redis`, `mail`,
`data_db`, `paging`, `storage`. Files stay below about 600 lines.

## TN24. Security posture

The defaults follow the OWASP ASVS where it applies. Every rejection has a test. Turnip is part of an experimental
language and is not a security claim.
