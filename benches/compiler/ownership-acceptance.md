# Stored-view integration checks (#2013, #2024)

Linux x86-64, LLVM 23.1.9. These are correctness checks, not whole-project performance benchmarks.
The checkout used `b35a2a54` and isolated ownership fixes. The table identifies the matching patches
on the review branch so the checks can be repeated after integration.

| Compiler / source | Check | Result |
|---|---|---|
| `b35a2a54` | Every `packages/*/carrot.toml`, source and package tests type-checked offline | 117/117. The first Radish process was killed on the shared host; its isolated rerun passed (113.72 s, peak RSS 3,879,340 KiB). |
| Borrowed pattern binding (`22c0f1a6`) | Native `tests/m06_conventions/unit` | 83/83 in debug, 83/83 in release; includes borrowed ordinary, short UTF-8 and long heap-backed strings. |
| `22c0f1a6` | Native `m04_data/unit`, `m05_ownership/unit` and `array_patterns/unit` conformance fixtures | All three passed in debug. |
| Iteration fixtures (`4fe039d0`, same compiler as above) | Native List, array, slice and Map iteration with borrowed short and long string fields | Two tests passed in debug and in release. |
| `4fe039d0` | `s3_http/server` loopback golden | Passed in debug, including the HTTP/1.1 `100 Continue` response and the echoed request body. |
| Callback composition (`55168a24`) | Native sort-key wrappers and retaining callback diagnostics | All five `m06_conventions/holder_callback*` fixtures passed in debug and release. |
| Iterator chains (`c69e9e27`) plus callback composition | Complete `std` source and test-code check, offline | Passed with zero diagnostics; unmodified sort and iterator tests both compile. |
| Same two changes | Canonical native `std` source-test runner, in a fresh checkout copy per profile | Debug: 496 passed, 0 failed, 0 ignored. Release: 496 passed, 0 failed, 0 ignored. |

From a checkout matching the compiler under test, set `CARROT` to its absolute executable path and
`CARROT_TEST_DRIVER` to the built conformance runner. Use a disposable checkout: checking local source
packages can refresh their lockfiles.

```sh
export CARROT_HOME="$(mktemp -d)" CARROT_PACKAGES="$PWD/packages" CARROT_NO_STD_CACHE=1 CARROT_JOBS=1
for manifest in packages/*/carrot.toml; do
  "$CARROT" check "${manifest%/*}" --tests --offline || exit 1
done
"$CARROT" check std --tests --offline || exit 1
for suite in tests/m06_conventions/unit tests/m24_stdlib/borrowed_iteration_storage.ct; do
  "$CARROT" test "$suite" && "$CARROT" test "$suite" --release || exit 1
done
"$CARROT_TEST_DRIVER" -j 1 m04_data/unit m05_ownership/unit array_patterns/unit s3_http/server
"$CARROT_TEST_DRIVER" -j 1 m06_conventions/holder_callback
"$CARROT_TEST_DRIVER" -j 1 --release m06_conventions/holder_callback
"$CARROT_TEST_DRIVER" check_source_tests std
"$CARROT_TEST_DRIVER" check_source_tests std --release
```

The 117-package result includes static checking of the test code; it does not mean every package's native
tests, foreign providers or hardware tests ran. The `100 Continue` fixture, native unit suites and all
496 `std` source tests above did execute.
