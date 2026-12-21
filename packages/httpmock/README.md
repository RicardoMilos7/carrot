# HTTP test doubles

`use httpmock` to test an HTTP client without contacting a remote service.
A `Mock` hosts routes on an ephemeral IPv4 loopback port. Configure exact
method/path, header and body matches with `RequestMatch`; supply a canned
`http.ServerResponse` and an expected call count to `Mock.expect`. Rules
are tried in order. Exhausted rules allow later rules to match; unmatched
calls get HTTP 500 and make `Mock.verify()` fail. Return that error with
`?` from a test to surface missing or unexpected calls in its output.

`Mock.calls()` retains up to 1,024 bounded request records including method,
path and matched rule ID, never query strings, headers or message bodies.
The server handle owns shutdown and also supports explicit `close()`.

For an explicitly selected HTTP response that is safe to keep,
`ResponseFixture.capture` reads up to 1 MiB of binary body data and retains
the status and Content-Type. It never writes a fixture automatically
and never keeps authentication or cookie headers. Review the body
before saving to a caller-selected file with `save_new`. `load` validates
the versioned fixture; `response` converts it to a canned response.
This is opt-in recording, not an automatic proxy.

Run the fixture-driven loopback, matching, count and binary replay tests:

```sh
carrot test --offline --lib packages/httpmock
```

Fixture saving validates the complete binary body before staging it in the
destination directory. It publishes only to a new filename; racing recorders
cannot overwrite one another or expose a partial fixture. A missing parent
directory is an error, not permission to create a new directory tree.
