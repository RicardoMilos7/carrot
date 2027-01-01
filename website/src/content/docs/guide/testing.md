---
title: Testing
description: test blocks, assertions, the ? operator in tests, attributes such as should_panic, and running tests with carrot test.
---

A test is a block of code that checks behavior. Tests live next to the code they check, in the same file, and `carrot test`
runs them. They are not part of a normal build, so they add nothing to the program you ship.

## Writing a test

A `test` item has a name in quotes and a body. Use an assertion to state what must hold:

```carrot
fn add(a: i32, b: i32): i32 {
    a + b
}

test "adds two numbers" {
    assert_eq(add(2, 3), 5)?
}

test "addition is commutative" {
    assert_eq(add(2, 7), add(7, 2))?
}
```

Two assertions cover most needs:

| Assertion | Passes when |
| --- | --- |
| `assert(condition)` | the condition is `true` |
| `assert_eq(a, b)` | `a` and `b` are equal |
| `assert_ne(a, b)` | `a` and `b` are different |

Each assertion inside a `test` block returns a `Result`, so it must end with `?` (discarding it is a compile error,
`E0306`). When an assertion fails, the test stops at that line and reports the values, and `?` is how that failure
reaches the test runner. Plain helper functions that do not return `Result` keep the panicking assertions of a normal
build.

In an ordinary function like `fn main(): Result<()>`, write `assert(condition)` without `?`. The language server,
`carrot lint`, `carrot fix`, and `carrot doc` keep that behavior, even in a file with tests. A test build (`carrot test` or
`carrot check --tests`) also makes assertions fallible in helpers that can propagate `AssertError`. Put helpers
that use `assert(condition)?` inside a `group` so they are test-only. In a suite with no `main`, the linter also
accepts top-level helpers that explicitly handle the result. For a shared assertion that should panic in
both builds, use a plain helper returning `()`.

`assert_eq` needs both values to have the same type. To compare a `String` with a `str`, view the `String` with `as_str()`
first, as the [quickstart](/getting-started/quickstart/) shows.

## Running tests

```console
$ carrot test .
test result: 2 passed, 0 failed
```

Pass a package directory, or a single `.ct` file. Extra words after the target filter the tests by name, so
`carrot test . adds` runs only the tests whose names contain `adds`. `carrot test . --list` prints the tests without
running them.

A failing test shows the assertion, the values that differ, and the location, and the summary counts it:

```console
$ carrot test .
---- test "adds wrongly" stderr ----
assertion failed: assert_eq(add(2, 3), 6) at src/main.ct:14:5: 5 != 6
FAIL adds wrongly
test result: 1 passed, 1 failed
```

`carrot test . --list` prints each test's name, one per line, without running anything.

When testing while developing, `carrot watch test .` reruns the suite after each edit. After a change it runs the tests of
the changed modules and the modules that import them first, in one build and test run, and then the remaining tests;
each selected test runs once. A failure in the changed modules stops before the remaining tests so the failure is not
buried. The first run, and changes outside the package's `src/` or that reach `main`, run the whole suite in declaration
order.

Tests run in parallel by default. Use `-j 1` to run them one at a time when they share something outside the program.
`CARROT_JOBS` sets the number when `-j` is not given.

Test programs leave no core dumps when they panic. Set `CARROT_CORE_DUMPS=1` to keep them.

## Attributes

A test can carry attributes, written as `#[...]` before the `test`:

```carrot
fn checked_divide(a: i32, b: i32): i32 {
    if b == 0 {
        panic("division by zero")
    }
    a / b
}

#[should_panic("division by zero")]
test "dividing by zero panics" {
    checked_divide(1, 0)
}

#[ignore]
test "a slow check" {
    assert(checked_divide(10, 2) == 5)?
}
```

| Attribute | Effect |
| --- | --- |
| `should_panic` | The test passes only if the body panics. `should_panic("text")` also requires the panic message to contain `text`. |
| `ignore` | The test is compiled and checked, but not run by default. `carrot test --include-ignored` runs it. |
| `timeout(ms)` | The test fails if it runs longer than `ms` milliseconds. |

A test that should fail cannot fail silently: `should_panic` turns the expected panic into the pass, and an unexpected panic
still fails the test.

## Where tests live

A test block can sit anywhere in a file, and a file can hold many tests. Tests can use private items of their own package. Keep
each test close to the function it checks, so a reader sees the rule and its check together.

Doc comments can also hold examples. A code block in a `///` comment is compiled and run as a test, so an example in the
documentation cannot go out of date. Doc tests reuse the package's pinned dependency resolution: a git dependency stays
on the commit in `carrot.lock` even if the branch moves, and `--locked`, `--offline`, and `--frozen` apply to doc tests
the same way as to ordinary tests. Under `--offline`/`--frozen`, a missing cached dependency is a setup failure rather
than a compile error that a `compile_fail` example could accept. The project's `carrot.lock` is never rewritten by a
doc test. Generated dependency paths are escaped in the temporary manifest, so examples also work from checkouts
with spaces, non-ASCII characters, and quotes in directory names on POSIX.

Each example runs in its own process, but examples are compiled together when they can be, which makes them much faster to
build. They may declare the same names. Add the `standalone` attribute (<code>```carrot,standalone</code>) to an example
that has to be the whole program.

When testing an official package such as `fonts`, `gpu`, `window`, or `radish` directly, its doc examples resolve
the same package source as its test blocks. This also works for a copied source-test package: there is no need to
point `CARROT_PACKAGES` at that copy. Other dependencies are still resolved normally, and the compiler never compiles
C files from the package being tested.

```sh
carrot test --release packages/fonts
carrot test --release packages/fonts --doc
```

## Leaks and allocation counts

`carrot test` builds the tests with a checking allocator. A test that passes but leaves memory allocated fails, and the
report names the line of every allocation that leaked.

The checking allocator also counts the blocks it hands out. `__alloc_count()` returns that count, so a test can check how
many allocations a piece of code makes:

```carrot
test "a reserved string grows without allocating" {
    let mut s = String.with_capacity(16)
    let before = __alloc_count()
    s.push_str("hello")
    s.push_str(", world")
    assert_eq(__alloc_count() - before, 0)?
}
```

The count only grows: a reallocation counts as a new block, and freeing a block does not lower it. Outside `carrot test`
there is no checking allocator, so `__alloc_count()` is always 0.

## Testing with tasks

A test that starts tasks should wait for them before it ends, with `join()`, as the [concurrency](/guide/concurrency/)
chapter shows. A test that leaves tasks running may see them finish or not, depending on timing.

## Test annotations, groups, and parameterized tests

Test attributes are annotations, and a `group` takes them as well as a `test`:

```carrot fragment
#[tag("math"), timeout(500)]
group "arithmetic" {
    #[case(1, 2, 3)]
    #[case(name: "zero", 0, 0, 0)]
    test "add" (a: i32, b: i32, want: i32) {
        assert_eq(a + b, want)?
    }

    #[ignore("waiting on backend")]
    test "pending" {
        assert(false)?
    }
}
```

Use `#[values(...)]` on parameters for Cartesian matrices, `#[cases_from("cases.json")]` for JSON-driven tables,
`#[files("testdata/*.in")]` with `assert_golden` and `--update-golden` for file-driven golden tests, and
`#[fixture]` / `#[use_fixture("...")]` for dependency-injected fixtures with automatic `Drop` teardown.

## Assertions, matchers, subtests, and test doubles

- **Structural diffs & helpers:** `assert_eq` formats structural diffs for structs, lists, and multi-line strings;
  `check` / `check_eq` record soft failures and continue; `assert_approx`, `assert_contains`, and
  `assert_unordered_eq` cover floats and collections.
- **Helper locations (`#[track_caller]`):** annotate assertion helpers with `#[track_caller]` so failures report
  the caller's line, and read it with `testing.caller()`.
- **Dynamic subtests & hooks:** take `t: &mut TestContext` for `t.run(...)`, `t.skip(...)`, `t.cleanup(...)`, and
  `t.log(...)`; use `#[before_each]` / `#[after_each]` for per-test lifecycle hooks.
- **Matchers & test doubles:** `std.testing` provides fluent matcher methods (`should_be`, `should_contain`,
  `should_be_some`, `Matcher<T>`, `eventually`, `continually`) and `Calls<Args>` / `Answers<Args, Ret>` for
  hand-written fakes.

## Review snapshot changes

A changed or missing snapshot fails `carrot test`. For file snapshots, the
runner leaves the full replacement beside the original as `.snap.new`.
Use `carrot test --review` to see each change and choose what to accept, or
`carrot test --bless` to accept them all.

The runner uses the official [`diff`](/api/diff/index.html) package for
unified previews. A preview is omitted if the two texts total more than
256 KiB or 2,048 lines. This doesn't affect the snapshot verdict or truncate
the full pending file.

## Scheduling, skips, flaky tests, property tests, virtual time, and mutation testing

- **Selection & scheduling:** `--tag`, `--exclude-tag`, `#[only]` (rejected under `--ci`), `#[resource("name")]`,
  `#[serial]`, `--sequential`, `--fail-fast[=N]`, and `--shuffle[=seed]`.
- **Skips & conditions:** `skip("reason")`, `assume(cond)?`, `#[only_if(os/arch/env/command)]`, `#[skip_if(...)]`,
  `#[pass_env("VAR")]`, `--short` + `#[long]`, and `--fail-on-skip`. Runtime skips and assumptions also work
  in `carrot test --target wasm32-browser`; the host runner records the reason without exposing the filesystem.
- **Flaky & property tests:** `--repeat N`, `--repeat-until-fail`, `#[retries(n)]`, `--no-retries`,
  `--fail-on-flaky`, `--seed <n>`, and `#[property(cases: N)]` with `Arbitrary` / `Gen`.
- **Virtual time, compile-fail, doc outputs, and mutation testing:** `#[virtual_time]` + `testing.advance(...)`,
  `#[deterministic]` + `--explore N`, `#[should_not_compile(code: "...")]`, `// Output:` / `// Unordered output:`
  in doc tests, and `carrot test --mutate` (with `#[no_mutate]` and `--mutate-baseline`).



### Generate nested inputs

Reflected structs can contain built-in arbitrary values such as `Option<String>`.
`List<i32>` and `List<String>` generate and shrink automatically.
For another element type, use `arbitrary_list` in your generator and
`shrink_list` in your shrinker. List elements must implement `Clone` for
shrinking so the candidates can preserve the unchanged entries.

```carrot
use std.testing.Arbitrary

struct Labels : Arbitrary, Clone, Debug {
    names: List<String>,
    fallback: Option<String>,
}

#[property(cases: 32)]
test "label inputs stay within the default generator bounds" (labels: Labels) {
    assert(labels.names.len() <= 12)?
    if let Option.Some(text) = labels.fallback {
        assert(text.len() <= 16)?
    }
}
```

On failure, the runner tries shorter lists and simpler values. An option can
shrink to `None`; a result keeps its `Ok` or `Err` branch. String prefixes end
at a Unicode character boundary. Replay the printed seed with `--seed`, or
keep a failing seed in the test's `regressions/` directory.

## Warm tests and changed-only runs

`carrot test .` still reports the full selected suite. For a test with a proven, unchanged passing result, it can reuse the pass without launching a process. For example, a test that calls a pure arithmetic helper with `assert(helper(2) == 4)?` depends on that helper too: changing it invalidates the result even if the test itself did not change. Tests that need the filesystem, a clock, the network, native libraries, hooks or an operation the compiler cannot prove pure still run every time.

```console
$ carrot test .
$ carrot test . --changed
$ carrot watch test .
```

With `--changed`, unchanged tests are **skipped**, not reported as new passes. Watch selects changed tests after the initial run. Human summaries distinguish executed and cached tests, and `--format json` includes the counts. Use an explicit name filter to debug one test, or set `CARROT_NO_VERDICT_CACHE=1` to execute all selected tests. Changing the compiler, target, profile or relevant environment requires a new pass. Explicit backend checks (for example `carrot test --backend llvm`), metrics and allocation-budget runs always execute the tests.

If you already use `carrot daemon start` with `CARROT_DAEMON=1`, ordinary and changed-only runs share the same verified pass records with the daemon. A pass is saved immediately, so restarting the daemon loses no results. A failed test in a standalone run revokes the same record; the next daemon-backed run has to execute it again.


## Pin a performance budget

Use `carrot test --metrics` to see heap requests, requested bytes and generated buffer-copy operations
for each native test. Add a limit such as `--max-heap-allocs 0` to catch a new allocation in a
critical path. `carrot bench --metrics` measures wall time in the normal executable and counters in
a separate instrumented executable so counting does not inflate the timing. A hardware instruction
count can be unavailable (for example, in a restricted container); absence is not zero.

For example, consider a package with one test and one bench of the same operation:

```carrot
fn squared(value: i64): i64 {
    value * value
}

fn main() {
    println("{}", squared(6))
}

test "square stays on the stack" {
    assert_eq(squared(6), 36)?
}

bench "square" {
    black_box(squared(black_box(6 as i64)))
}
```

```sh
carrot test . --max-heap-allocs 0
carrot bench . --metrics --save-baseline original
# After editing the package, on the same host and with the same profile:
carrot bench . --baseline original --fail-on-regression 5 --format json
```

The first command fails if the test body requests even one heap allocation. The second saves
`target/carrot/bench/original.json` in the package. The third automatically collects the same
operation metrics. For example, an allocation count changing from `0` to `1` fails even if the
two wall times are indistinguishable. A saved `"retired_instructions": null` is **not** an
instruction budget of zero: the comparison skips that counter unless both runs measured it.

To inspect generated code without running the application, use
`carrot profile --static app.ct --release --json`. Its per-function check counts describe static
**sites** surviving code generation, not how many times a branch was taken. A matching test exercises
the input cases you care about; timing and static checks answer different questions.
