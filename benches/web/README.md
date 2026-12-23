# Web framework comparison

The same small service written in Turnip and in twelve other frameworks, and `run.py`, which measures them against each
other and writes `results.json`. No results are committed yet: they should come from a server of its own, with the load
made by another machine. `run.py` still starts the server and makes the load on one machine.

## The work

| Route | What it measures |
| --- | --- |
| `GET /api/plaintext` | routing and writing a fixed text |
| `GET /api/json` | writing a small JSON object |
| `POST /api/users/42/orders` | a path parameter, reading and validating a JSON order with five items, and a JSON answer |

Before it measures, `run.py` checks that every framework gives the same answers and refuses three bad orders: an invalid
email, a quantity out of range, and an empty article number.

## Rules

- Each application is written the way the documentation of its framework shows, with its usual validation: annotations,
  derives, or a schema. No application parses HTTP or JSON by hand.
- Release builds and production settings, no access log.
- Frameworks run without middleware they do not add themselves. Turnip is measured twice: `App.bare()`, which is
  comparable with the others, and `App.new()` with its default middleware.
- The server gets the first six logical processors, the load generator ([oha](https://github.com/hatoo/oha)) the rest.
  Node and Python run one process per processor of the server.
- 64 connections, no pipelining. Every route is warmed up first. Each round starts at another place of the
  list. The result is the best round of each route, because other programs on the machine can only slow a round down;
  `rounds` in `results.json` has the requests per second of every round.

## Read the numbers with care

- On one machine the server and the load generator share memory and caches, and loopback is not a network. The order can differ on Linux, where most of these frameworks are
  tuned: uvicorn has no uvloop on Windows, for example.
- Elysia runs as one process, because Bun cannot share a port between processes on Windows. On Linux it would use all
  six processors.
- Both Laravel applications include the default middleware of their framework's API routes.
- The Rust applications use mimalloc, as Laravel's own template does. Turnip uses the allocator of the C runtime.
- A handler that queries a database spends its time there. These differences then matter little.

## Run it

Install Rust, Go, .NET 10, Java 25, Node, Bun, Python 3 with `psutil`, and `oha`. Then, in this folder:

```sh
carrot build turnip --release -o turnip/turnip          # add .exe on Windows, here and below
for app in actix axum laravel-rust; do (cd $app && cargo build --release); done
for app in fiber gin laravel-go; do (cd $app && go build -o $app .); done
dotnet publish aspnet -c Release -o aspnet/bin/out
(cd spring && gradle bootJar)
(cd fastify && npm ci); (cd express && npm ci); (cd elysia && bun install --frozen-lockfile)
python -m venv fastapi/.venv && fastapi/.venv/bin/pip install -r fastapi/requirements.txt

python run.py                                           # every framework, writes results.json
python run.py -o try.json --rounds 1 turnip axum        # only some of them
```

## Versions

Actix Web 4.24.2, Axum 0.8.9, Laravel for Rust 0.5.0, Fiber 3.8.0, Gin 1.12.0,
Laravel for Go 0.5.0, ASP.NET Core 10, Spring Boot 4.2.1, Elysia 1.4.34, Fastify 5.12.10, Express 5.3.0,
FastAPI 0.168.4. Runtimes: Go 1.27.4, Java 25.0.3, Node 26.13.1, Bun 1.4.4, Python 3.15.2.
