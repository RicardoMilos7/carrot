# Calling Newtonsoft.Json from Carrot

This intentionally small native example invokes the real NuGet package `Newtonsoft.Json` 13.0.3,
with the generated `JsonConvert` static methods. It verifies `bool` and `i32` overloads. The
first overload is `to_string`; subsequent exact CLR overloads have deterministic numeric suffixes,
with parameter names/types displayed in completion.

Install .NET SDK 8.0.428 yourself and expose its absolute `dotnet` executable as `CARROT_DOTNET`
(or put it on your PATH). From this directory:

```sh
carrot fetch
carrot run --locked --offline
```

The Linux x86-64 graph is checked in; `fetch` prepares the current desktop host's pins and the
editor. It verifies the official catalog's SHA-512 hash and the `.nupkg` SHA-256, chooses `net6.0`
assets for the default `net8.0` framework, and does not execute package MSBuild code. Only `run`
launches the generated managed adapter and calls the selected library. The adapter is built
without package `.props` or `.targets`. Expected output: `42`.

The generated binding subsets deliberately omit arbitrary CLR object/generic overloads.
See [the NuGet dependency specification](../../spec/nuget-deps.md) and its local adversarial fixture
in `tests/check_nuget_deps.py` for the supported shapes, typing and cache safety rules.
