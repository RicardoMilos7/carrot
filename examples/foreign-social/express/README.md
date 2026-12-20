# Express and Carrot on Node or Bun

`carrot.toml` pins Express 5.1.0 and its separately published TypeScript
declarations. Carrot resolves and checksums the complete npm graph without
running npm, npm scripts, or package code. Run the loopback smoke test:

```sh
python3 examples/foreign-social/express/check.py --carrot ./target/ci/carrot
```

The first run uses the registry; `--offline-cache DIRECTORY --lockfile PATH`
reuses verified archives and the corresponding lockfile. `carrot fetch` produces `carrot.foreign.lock`;
commit that file for applications. The second Carrot build is locked and offline.
The demo runs under Node 24.24.0 or Bun 1.3.8 (`--node /path/to/bun`).
The resolver itself requires Node.js. The server is not a browser example.

There are two actual Express applications:

- `src/serve.ct` creates the verified Express 5 app with
  `express.application()`, registers routes and owns the listener. The typed
  Carrot callback receives request snapshots and retains the feed in a local
  Carrot model across requests. Express app and HTTP objects stay in the
  Node/Bun child. A typed request ticket expires if it was never claimed
  before the client disconnected or timed out; replies cannot cross sessions
  or complete a different HTTP request.
- `server.mjs` takes the opposite direction: Express owns routing and calls
  the annotated Carrot domain module through its generated JavaScript client.

The same `Post` record and UTF-8 length rules are shared by both directions
and by the other language hosts. The Carrot-owned app currently covers
literal paths and named path parameters, repeated query values, bounded
UTF-8 request snapshots, text and JSON responses, and owned start/stop.
It does not expose arbitrary JavaScript middleware or Express object graphs.
A handler that already claimed a request can finish its work if the client
disconnects, as with a normal HTTP server. The examples listen on local
loopback and do not implement authentication or deployment.

The server smoke checks `/health`, `GET /posts`, and `POST /posts`: creation
returns 201, invalid input returns 400, and rejected posts aren't stored. Its
in-memory feed has a 128-post limit and is neither durable nor authenticated.

Measured once on Linux x86-64, Node 24.24.0, using the repository's prebuilt
Carrot compiler: JavaScript schema generation 0.053 s, Carrot export runner
build 4.211 s, public npm resolver + 82 archive staging 22.352 s, offline
locked npm replay 0.575 s (with a warm verified cache). JavaScript host has no
separate compilation step. Network and compiler timings are separate, and
platforms/toolchains may differ.
