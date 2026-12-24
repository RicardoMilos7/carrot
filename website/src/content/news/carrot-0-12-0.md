---
title: "Carrot 0.12.0: Turnip, Mobile Radish, Stored Views, and 38 New Packages"
description: "Carrot 0.12.0 introduces the Turnip web framework, native Android and iOS apps with Radish, views stored in ordinary structs and collections, 38 new official packages, custom lints, and faster edit-and-check loops."
date: 2026-12-24
author: "Carrot Team"
version: "0.12.0"
---

Carrot **0.12.0** is out. It adds a web framework, takes Radish to phones, lets you keep views in ordinary data structures, and improves the tools you run all day.

Install or upgrade with the toolchain manager:

```bash
carrot toolchain install 0.12.0
```

---

## Turnip: a web framework

**[Turnip](/turnip/)** is Carrot's batteries-included web framework, built on the `http` package. A route is a closure or an annotated controller method, with typed extractors and no macros, build scripts, or generated files.

```carrot
use turnip.{App}

fn main(): Result<()> {
    App.new().get("/", || { "Hello, World!".to_string() }).run()
}
```

It covers validation and OpenAPI, sessions and authentication, views, static files, WebSockets and server-sent events, background jobs, scheduling, caching, mail, database access, and storage. A `turnip` command line creates projects, rebuilds on save, lists routes, and runs migrations.

Turnip is new and still experimental. Start with the [Turnip documentation](/turnip/) and its example applications.

---

## Radish on Android and iOS

The Radish CLI now packages an annotated app as an **Android APK or an iOS application**. These are native hosts, not a web view: the same model, update, and view run with native presentation, touch, text input, and accessibility adapters. See [Run Radish on Android and iOS](/radish/docs/mobile/).

Hosted verification uses the Android Emulator and the iOS Simulator. Test on real devices before you rely on it.

Radish also has a new look and a larger toolbox:

- **New default theme** based on shadcn/ui's zinc palette, with the Inter typeface embedded so text renders the same on every machine, and icons rasterized at their exact device size.
- **A project CLI** to create, check, watch, build, and bundle apps.
- **More widgets and tools**: docking panels, a timeline, a diff viewer, grid spans, sticky section headers, rebindable shortcuts, component stories, record and replay, and traces for effects and reconciliation.

---

## Store views in your own types

Views no longer have to live in a single local. A `str` or slice can be kept in a **struct field, a tuple element, or a collection**, and the borrow follows it there. There are still no lifetime annotations: the checker works from one function body and the signatures it calls.

A function can also return a view that may come from any of several inputs, and the compiler works out which ones. Owning closures infer their captures, and closure types can require `+ Send` and `+ Sync`. The [ownership guide](/guide/ownership/) explains the rules.

---

## 38 new official packages

Use any of them with `use <name>`; they ship with the compiler.

| Area | Packages |
| --- | --- |
| Web and protocols | `turnip`, `jsonrpc`, `mqtt`, `email`, `httpmock` |
| Data and science | `dataframe`, `blas`, `charts`, `geo`, `geometry`, `graph`, `netcdf`, `units`, `probabilistic`, `color` |
| Application building blocks | `appdirs`, `kv`, `cron`, `diff`, `i18n`, `state_machine`, `midi`, `webvtt`, `vector_pdf`, `test_support` |
| Native and hardware | `affinity`, `cpu`, `iouring`, `zerocopy`, `serial`, `usb`, `bluetooth`, `lua`, `miniaudio`, `glfw`, `sdl3`, `raylib`, `box2d` |

The `db` package gained a query builder, row decoding, and migrations, `http` gained streaming bodies, upgrades, and HTTP/2 serving, `crypto` gained Argon2id, scrypt, and bcrypt, and `math` gained sparse matrices and an ODE solver.

Coverage of the native packages varies by backend and platform, and fixtures with mock devices do not verify real hardware. Check [Status and limitations](/reference/status/) before you depend on one.

---

## Linting and editing

- **Custom lints**: write a lint in `lints/<name>.ct` against the typed model in `std.lint`. It takes the same levels and suppression comments as a built-in lint. See [custom lints](/guide/style-guide/#custom-lints).
- **Lint expectations**: `// lint: expect(name, reason = "...", until = "...")` suppresses a finding and tells you when the suppression goes stale or expires.
- **Incremental linting**: after an edit, only the modules whose findings can change are linted again.
- **Watch**: `carrot check --watch` joins build, test, and run. Watched tests run the affected ones first, `run` stops the program's whole process tree before restarting it, and new path dependencies are picked up as you add them.
- **Safer formatting**: `carrot fmt` replaces files atomically and will not overwrite a newer save it detects.
- **Editor**: the language server now sends semantic-token changes instead of the whole file.

---

## Builds, tests, and diagnostics

- **Size optimization**: `opt-level = "s"` and `"z"`, or `-Os` and `-Oz`.
- **Test verdict caching**: `carrot test --changed` skips tests that already have a valid passing result.
- **Resident daemon (opt-in)**: set `CARROT_DAEMON=1` to reuse analysis between commands.
- **Faster hashing**: SHA-256, CRC-32, and CRC-32C use the CPU's instructions when it has them.
- **Much lower memory use** for doc tests and multi-target builds, after fixing leaks in the compiler.
- **New tools**: `carrot debug --symbolize` for panic traces from stripped binaries, `carrot compile-fail` for expected-error fixtures, `carrot repro` for reproduction records, `[tasks]` with `carrot task` for workspace commands, `carrot check --emit-index` for a semantic index, and `carrot tree --format dot`.

---

## What may break

Carrot is still pre-1.0. When you upgrade, look out for:

- **A stricter borrow checker.** Some programs that stored a view through a pattern, a closure, a method, or a raw pointer compiled before although the view could dangle. They are now rejected.
- **Compile-time evaluation** now uses your hand-written `Clone`, `Eq`, `Ord`, and `Hash`, so a `const` that depended on the old behavior can produce a different value.
- **Radish's appearance** changed: new colors, typeface, and control sizes. The previous colors are available as `ClassicLight` and `ClassicDark`.

---

## Try it out

Download `0.12.0` from the [GitHub Release](https://github.com/RicardoMilos7/carrot/releases/tag/v0.12.0) or follow the [Installation Guide](/getting-started/installation/). For every commit in this release, browse the [v0.11.0...v0.12.0 changelog](https://github.com/RicardoMilos7/carrot/compare/v0.11.0...v0.12.0).
