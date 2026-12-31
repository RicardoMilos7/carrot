# Non-escaping iterator predicate allocation measurements (#2313)

The fixture `tests/m12_closures/callback_frame_records.ct` executes 256
capturing lookups and compares the results with an imperative search. It also
calls a mutating predicate, passes a callback through an unproved forwarding
function, and creates two owned closures that escape their creating function.
Every case must execute, including the negative controls.

The baseline compiler was dev `c93b232c` and the candidate integrated compiler
was `cb0036e7`, both LLVM 23.1.9 on Linux x86-64. The browser rows were actual
`wasm32-browser` execution in the Node-hosted runner, not source checking.
Debug and Release had identical results for each row. These operation counters
measure successful heap requests / requested bytes, not RSS or elapsed time.

| Case | Linux before | Linux after | Browser before | Browser after |
|---|---:|---:|---:|---:|
| Borrowed `Iterator.position` | 257 / 2,096 | 1 / 48 | 257 / 1,048 | 1 / 24 |
| Direct loop (control) | 1 / 48 | 1 / 48 | 1 / 24 | 1 / 24 |
| Mutating predicate | 256 / 2,048 | 0 / 0 | 256 / 1,024 | 0 / 0 |
| Forwarded literal | 1 / 8 | 1 / 8 | 1 / 4 | 1 / 4 |
| Two escaped owned closures | 2 / 8 | 2 / 8 | 2 / 8 | 2 / 8 |

The remaining allocation is the list initialization. The synchronous callback
itself has zero heap requests. This is safe only when the checked callee uses the
borrowed argument for local nonconsuming invocation; owning/captured/forwarded
or otherwise unproved cases keep the original allocated record. The optimization
is also disabled where an optional cached lowering cannot fingerprint the proof.

Reproduce with a matching compiler/SDK and, for the browser lane, the Node runner:

```sh
for profile in '' '--release'; do
  carrot test tests/m12_closures/callback_frame_records.ct --offline -j1 --metrics --format json $profile
  carrot test tests/m12_closures/callback_frame_records.ct --target wasm32-browser --offline -j1 --metrics --format json $profile
done
```

All 69 existing closure package tests passed on Linux in Debug and Release.
The new fixture's native and browser runs each passed five cases; Windows x86-64,
Apple Silicon and WASI passed source checks, not native execution. ASan address
checks (with environment-gated LeakSanitizer disabled because this sandbox denies
its ptrace operation) and UBSan each passed the five cases. Ordinary native tests
also passed Carrot's own checking allocator; no LeakSanitizer claim is made.
