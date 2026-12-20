---
title: Language guide
description: Learn Carrot in order, from expressions and functions to types, ownership, generics, and concurrency.
---

Start with [installation](/getting-started/installation/) and the [quickstart](/getting-started/quickstart/) if you haven't run a Carrot program yet. The chapters below teach the language itself. Find library documentation and tutorials in [Official packages](/packages/).

## 1. Start and build a program

- [Basics](/guide/basics/) introduces bindings, primitive types, mutability, and expressions.
- [Control flow](/guide/control-flow/) covers conditions, loops, `break`, and `continue`.
- [Functions](/guide/functions/) explains parameters, return values, and default or named arguments.
- [Strings and formatting](/guide/strings-and-formatting/) covers `String`, `str`, interpolation, and display.

## 2. Model data and handle errors

- [Structs and methods](/guide/structs-and-methods/) and [enums and matches](/guide/enums-and-match/) show how to model data and enumerate possible states.
- [Ownership and borrowing](/guide/ownership/) explains when a value moves, copies, or can be borrowed.
- [Errors](/guide/errors/) shows how to return, propagate, and handle a `Result`.
- [Collections](/guide/collections/) covers `List`, `Map`, `Set`, and slices.

## 3. Reuse code and control execution

- Learn [closures and iterators](/guide/closures-and-iterators/) and [generics and interfaces](/guide/generics-and-interfaces/) to reuse behavior without duplicating code.
- Compare [globals](/guide/globals/), [constant evaluation](/guide/const-evaluation/), and [reflection and derives](/guide/reflection-and-derives/) to see what the compiler can do before your program starts.
- Use [concurrency](/guide/concurrency/) for tasks, threads, and message passing.

## 4. Build and maintain a project

- [Packages and modules](/guide/packages-and-modules/) covers source layout, `carrot.toml`, dependencies, and workspaces.
- [Testing](/guide/testing/) explains `carrot test`, fuzzing, and checks for weak tests.
- [Style guide](/guide/style-guide/) gives conventions for everyday code and reviews.

## Work with other languages

- [Language interop](/guide/language-interop/) helps you choose a bridge and call in either direction.
- [Foreign packages](/guide/foreign-packages/) walks through npm, PyPI, crates.io, Maven, and offline builds.
- [Rust interop](/guide/rust-interop/) covers local crates, registry shims, generics, and async calls.
- [C interop](/guide/c-bridge/) covers headers, linking, ownership, and callbacks.

Looking for a complete program? Browse the [examples](/examples/). If you already know another language, start with the [comparison guides](/coming-from/). See [reference](/reference/) for command flags, the standard library, and diagnostics.
