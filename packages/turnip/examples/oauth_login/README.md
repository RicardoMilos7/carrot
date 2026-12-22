# oauth_login

"Sign in with ..." by OpenID Connect (`OAuthLogin` over the `oauth` package): the authorization code flow with
`state` (used once), `nonce`, PKCE, a validated ID token, a server-side session, and a protected page. The mock
provider in `src/provider.ct` signs "Ada" in without asking, so no account and no network are needed.

## Run

```sh
cd packages/turnip/examples/oauth_login
carrot run --release .   # the application on 8080, the mock provider on the port of `oauth.issuer` (8081)
carrot test .
```

Then open http://127.0.0.1:8080/login, or:

```sh
curl -c jar -b jar -o /dev/null -w '%{redirect_url}\n' http://127.0.0.1:8080/login   # to the provider
curl -o /dev/null -w '%{redirect_url}\n' '<that address>'                            # back to /callback
curl -i -c jar -b jar '<the callback address>'                                       # 303 to /me
curl -b jar http://127.0.0.1:8080/me
curl -i http://127.0.0.1:8080/me                                                     # 401 without the session
```

**Known problem:** `carrot run .` without `--release` aborts with `panic: stack overflow` on `/callback`: finishing the
sign-in needs more than the 256 KiB stack of a request's task in a debug build.

## A real provider

`turnip.toml` holds development values only. In the release profile (`TURNIP_PROFILE=release`) the mock provider is
not started and the application refuses a `dev-only-` client secret; set `TURNIP_OAUTH__ISSUER`,
`TURNIP_OAUTH__CLIENT_ID`, `TURNIP_OAUTH__CLIENT_SECRET`, and `TURNIP_OAUTH__REDIRECT_URI`. Discovery runs when the
application is built, so a wrong issuer stops the start.
