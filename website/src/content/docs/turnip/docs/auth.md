---
title: Authentication and authorization
description: Guards, the Auth extractor, roles and permissions, and helpers for passwords and tokens.
---

`Authenticate` runs guards until one finds a user. A handler takes `Auth<U>` and gets that user, or the request is
answered with 401. For pages, [`App.login_redirect`](/turnip/docs/responses/) sends a browser to the sign-in page
instead.

```carrot
use turnip.{ApiKeyGuard, App, Auth, Authenticate, Identity, TestClient}

fn whoami(who: Auth<Identity>): String {
    who.user.id.clone()
}

fn app(): App {
    let keys = ApiKeyGuard<Identity>.new("x-api-key").key("k-7f3a", Identity.new("build-bot"))
    App.new()
        .layer(Authenticate.new().guard<Identity, ApiKeyGuard<Identity>>(keys))
        .get("/me", whoami)
}

test "a key signs in" {
    let client = TestClient.new(app())
    client.get("/me").send().expect_status(401)
    client.get("/me").header("x-api-key", "k-7f3a").send().expect_text("build-bot")
}
```

## Guards

| Guard | Reads |
| --- | --- |
| `SessionGuard<U>.new(load)` | the user that `login` stored in the session |
| `BearerGuard<U>` | a JWT; an algorithm allow-list, `exp`, and optionally `nbf`, `iss`, `aud`; keys given or from a JWKS URL |
| `BasicGuard<U>.new(realm, check)` | HTTP Basic; serve it only over HTTPS |
| `ApiKeyGuard<U>.new(header)` | keys in a header, kept as SHA-256 and compared in constant time |

`Option<Auth<U>>` allows a request without a user. A request with wrong credentials is refused even on an open route.
`U` implements `Principal`; `Identity` already does.

## Signing in with a session

```carrot
use turnip.{App, Auth, Authenticate, Identity, MemorySessionStore, Request, SessionGuard, SessionLayer, login, logout}

fn user(id: str): Option<Identity> {
    Option.Some(Identity.new(id).role("member"))
}

fn main(): Result<()> {
    App.new()
        .layer(SessionLayer.new(MemorySessionStore.new(10000)))
        .layer(Authenticate.new().guard<Identity, SessionGuard<Identity>>(SessionGuard<Identity>.new(user)))
        .post("/login", |req: &Request| {
            // Check the password first, with `PasswordHasher` and `LoginThrottle`.
            login(req, &Identity.new("ana"))
            "signed in".to_string()
        })
        .post("/logout", |req: &Request| { logout(req) })
        .run()
}
```

`login` gives the session a new identifier and a new CSRF token. `logout` destroys it.

## Roles and permissions

```carrot
use turnip.{Controller, authenticated, can, get, post, public, roles, routes}

#[routes("/admin"), authenticated]
struct Admin : Controller {}

Admin {
    #[get("/"), roles("admin")]
    fn index(&self) {}

    #[post("/posts"), can("posts.edit")]
    fn edit(&self) {}

    #[get("/health"), public]
    fn health(&self) {}
}
```

A method's access annotations replace all of its controller's. No user is 401; a missing role or permission is 403.
A permission is decided by the `Gate` rule of that name (`Gate.new().define(name, rule)`, provided to the app), or
else by `Identity.permissions`. For one record, `who.authorize(&resource, policy)` returns 403 when `policy` says no.

## Throttling sign-in

Call `attempt(req, name)` before you check the password, and `succeeded(req, name)` when it was right.

```carrot
use turnip.{App, Error, LoginThrottle, Request, State, TestClient}

fn sign_in(req: &Request, throttle: State<LoginThrottle>): Result<String, Error> {
    throttle.get().attempt(req, "ana")?
    // Check the password here, then `throttle.get().succeeded(req, "ana")`.
    Result.Ok("wrong password".to_string())
}

test "the second try is refused" {
    let client = TestClient.new(App.new().provide(LoginThrottle.new(1, 60)).post("/login", sign_in))
    let _ = client.post("/login").send().expect_status(200)
    let _ = client.post("/login").send().expect_status(429)
}
```

- A try is counted per name **and** client address (an IPv6 /64), so a stranger cannot lock somebody else's account.
  Past `max` the answer is 429 with `Retry-After`.
- A much higher count for the name alone, from any address, only delays each try. `slow_down(after, delay)` sets it.
- `attempt_key(key)` and `succeeded_key(key)` limit anything else, such as password reset mails.
- It holds at most 10,000 keys.

## Other helpers

- `PasswordHasher.new()`: Argon2id, a few hashes at once, and `verify` says when to rehash. Call `dummy_verify`
  for unknown users.
- `LoginThrottle.new(max, window_secs)`: limits password tries ([below](#throttling-sign-in)).
- `RememberTokens.new(store)`: remember-me tokens, used once.
- `sign_url` and `verify_url`: links that expire.
- `issue_token` and `verify_token`: password reset and email verification.
- `OAuthLogin.new(client)`: the OpenID Connect code flow with state, nonce, and PKCE.

In tests, `client.acting_as(identity)` signs every request in without a guard.
