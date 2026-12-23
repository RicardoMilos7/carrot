# Stored-view integration checks (#2013, #2024)

Linux x86-64, LLVM 23.1.9. These are correctness checks, not whole-project performance benchmarks.

| Compiler / source | Check | Result |
|---|---|---|
| `b35a2a54` | Every `packages/*/carrot.toml`, source and package tests type-checked offline | 117/117. The first Radish process was killed on the shared host; its isolated rerun passed (113.72 s, peak RSS 3,879,340 KiB). |
| `92c3b019` | Native `tests/m06_conventions/unit` | 83/83 in debug, 83/83 in release; includes borrowed ordinary, short UTF-8 and long heap-backed strings. |
| `92c3b019` | Native `m04_data/unit`, `m05_ownership/unit` and `array_patterns/unit` conformance fixtures | All three passed in debug. |
| `91e5c48a` (same compiler as `92c3b019`) | Native List, array, slice and Map iteration with borrowed short and long string fields | Two tests passed in debug and in release. |
| `91e5c48a` | `s3_http/server` loopback golden | Passed in debug, including the HTTP/1.1 `100 Continue` response and the echoed request body. |

From a checkout matching the compiler under test, set `CARROT` to its absolute executable path and
`CARROT_TEST_DRIVER` to the built conformance runner. Use a disposable checkout: checking local source
packages can refresh their lockfiles.

```sh
export CARROT_HOME="$(mktemp -d)" CARROT_PACKAGES="$PWD/packages" CARROT_NO_STD_CACHE=1 CARROT_JOBS=1
for manifest in packages/*/carrot.toml; do
  "$CARROT" check "${manifest%/*}" --tests --offline || exit 1
done
for suite in tests/m06_conventions/unit tests/m24_stdlib/borrowed_iteration_storage.ct; do
  "$CARROT" test "$suite" && "$CARROT" test "$suite" --release || exit 1
done
"$CARROT_TEST_DRIVER" -j 1 m04_data/unit m05_ownership/unit array_patterns/unit s3_http/server
```

The 117-package result includes static checking of the test code; it does not mean every package's native
tests, foreign providers or hardware tests ran. The `100 Continue` fixture and native unit suites above
did execute.
