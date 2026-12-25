---
title: Packages
description: Find the right official Carrot package for your project, see a working example, and open the generated API reference.
---

Official packages cover the work between the language and your application: reading a file format, talking to a
service, making images, or working with code in another language. Pick a category by what you want to build.
Each page shows what the packages do, how to choose between them, and where to find their public API.

## Find a package

- [Application tooling](/packages/application-tooling/) — write a CLI, load settings, observe a running service,
  or work with processes, files, and the operating system.
- [Formats and text](/packages/formats/) — read JSON or CSV, work with binary formats, parse text, or unpack archives.
- [Networking and security](/packages/networking/) — build requests and servers, talk to a peer, resolve a name,
  or add secure transport and authentication.
- [Databases](/packages/databases/) — query a local SQLite file, connect to a SQL server, or work with documents and
  caches.
- [Graphics, audio, and windows](/packages/graphics-and-media/) — decode images and audio, rasterize a scene, draw
  with the GPU, or get events from a native window.
- [Math and data structures](/packages/math-and-data/) — calculate exactly, process vectors, generate identifiers, or
  choose a collection that suits your data.
- [Runtime bridges](/packages/runtime-bridges/) — call existing JavaScript, Python, Kotlin, C#, or Swift code, and
  expose Carrot to those languages.

Building a web application? Start with [Turnip](/turnip/) and its [documentation](/turnip/docs/).

Building a terminal interface? Start with [Beet](/beet/) and its [documentation](/beet/docs/).

Building a desktop, browser, or native mobile UI? Start with [Radish](/radish/)
and its [own handbook](/radish/docs/). Install the [Radish CLI](/radish/docs/cli/#install-the-cli)
or follow [Android and iOS setup](/radish/docs/mobile/). For exact signatures, type parameters, and error types,
use the [generated API reference](/api/). To measure an application change, see [benchmarking](/packages/benchmarks/).

## Add and import an official package

In an existing Carrot project, run:

```sh
carrot add json
```

This records the official package in `carrot.toml`:

```toml
[dependencies]
json = true
```

Then import it. For example, put this in `src/main.ct` and run `carrot run` from the project directory:

```carrot
use json

struct Notice : Deserialize {
    message: String,
}

fn main(): Result<()> {
    let notice = json.from_str<Notice>(r#"{"message":"Hello from JSON"}"#)?
    println(notice.message)
    Result.Ok(())
}
```

For a single-file program, `carrot run main.ct` can resolve an official package from its `use` declaration.
In a project, declaring it in the manifest makes your dependency visible to teammates and tools. These packages
ship with Carrot; they aren't fetched from an outside registry by `carrot add json`. Some link a system
library or run a separately installed runtime. The package's page calls those prerequisites out.

- Looking for strings, lists, files, or tasks? Start with the [standard library](/reference/standard-library/),
  which is built in and doesn't need `carrot add`.
- Adding a Carrot package from a Git repository or another directory? See [packages and modules](/guide/packages-and-modules/).
- Adding a dependency from npm, PyPI, crates.io, or Maven? See [foreign packages](/guide/foreign-packages/).
