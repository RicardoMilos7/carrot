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

Express uses callbacks, overloaded request/response methods, and stateful app
objects. These do not fit the generated JSON data-call ABI; do not model an
Express app as an untyped pointer or silently erase its method types. The
example uses the dependency's checked `express.npm_entry_path()` and lets its
native JavaScript host own HTTP and those objects. The host calls the exported
Carrot domain function through a generated schema. The same `Post` record and
UTF-8 length rules are shared by the other language hosts.

The server smoke checks `/health`, `GET /posts`, and `POST /posts`: creation
returns 201, invalid input returns 400, and rejected posts aren't stored. Its
in-memory feed has a 128-post limit and is neither durable nor authenticated.

Measured once on Linux x86-64, Node 24.24.0, using the repository's prebuilt
Carrot compiler: JavaScript schema generation 0.053 s, Carrot export runner
build 4.211 s, public npm resolver + 82 archive staging 22.352 s, offline
locked npm replay 0.575 s (with a warm verified cache). JavaScript host has no
separate compilation step. Network and compiler timings are separate, and
platforms/toolchains may differ.
