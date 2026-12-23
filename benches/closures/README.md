# Stored and marked callbacks (#2021, #2022)

A release-mode callback processes ten million black-boxed integers with a captured offset. One task returns the
checksum plus one. An independently computed integer result checks both operations; a failed check aborts.
The same template, loop and process output are used for three cases:

1. Baseline compiler, explicit owning closure annotation plus an in-place closure passed to a generic task API.
2. Candidate compiler, the **same source** as (1): an apples-to-apples compiler comparison.
3. Candidate compiler, use-inferred stored callback and stored `FnOnce(): i64 + Send`. Compare (2)/(3) to
   distinguish the newly accepted idiom from a compiler change.

Use native, comparable builds of both drivers. On a quiet machine:

```sh
python3 benches/closures/measure.py --baseline /path/to/old/carrot --candidate /path/to/new/carrot --verify-only
python3 benches/closures/measure.py --baseline /path/to/old/carrot --candidate /path/to/new/carrot --samples 9
```

The timing run warms each case once, keeps separate per-compiler dependency caches, uses a fresh application output
for each sample, compiles LLVM release with one worker, and rotates case order. It reports every measurement and
the median compile/link and process timings separately. Process time includes startup, computation and task
startup/join; it is **not** a per-invocation dispatch cost. For repeated runs pass `--keep-cache DIR`. Do not
attribute small differences among noisy timings to the marker itself: it has no runtime representation.
