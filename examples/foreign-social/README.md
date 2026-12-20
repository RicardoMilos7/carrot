# A shared Carrot social-feed domain module

The HTTP framework owns HTTP and JSON; a generated typed client calls the
same Carrot `make_post` function from either host. This loopback-only sample
keeps up to 128 posts in memory. It deliberately omits authentication,
persistence, and production deployment.

```sh
python3 examples/foreign-social/check.py csharp --carrot ./target/ci/carrot
python3 examples/foreign-social/check.py swift --carrot ./target/ci/carrot
```

Use a local .NET 8 SDK or Swift toolchain. The .NET example restores with all
NuGet feeds disabled. The Swift example resolves Hummingbird 2.17.0 and its
committed dependencies with SwiftPM. This is an explicit example build, not
part of Carrot's registry integration or language server.

## Choose a host

| Host | Example | Interop boundary |
| --- | --- | --- |
| Express (Node or Bun) | [Express](express/) | Carrot locks and stages the npm graph; the JS host calls the generated Carrot client. |
| FastAPI / Uvicorn | [FastAPI smoke runner](check_fastapi.py) | Carrot verifies the wheel graph and the Python host calls the generated Carrot client. |
| Axum | [Axum](axum/) | Carrot imports a registry crate directly and links a Rust HTTP facade. |
| Ktor CIO | [Ktor](ktor/) | Carrot locks the Maven graphs; the Kotlin host calls the generated Carrot client. |
| ASP.NET Core | [C# project](csharp/) | .NET hosts HTTP and calls the generated Carrot client. |
| Hummingbird | [Swift project](swift/) | SwiftPM builds the host and calls the generated Carrot client. |

The examples keep framework-specific request objects, callbacks, and executors
in the host. They exchange typed post values with Carrot; they are not claims
that arbitrary foreign object types can be imported directly.

Each check starts the server on an ephemeral loopback port, reads the empty
feed, creates a Unicode post, rejects empty and oversized UTF-8 input, checks
that refused posts were not recorded, and shuts the process down. Pass
`--work-dir` pointing to an empty directory to retain build artifacts and
repeat the timings in the same directory.
