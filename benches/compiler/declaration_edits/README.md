# Add/remove one unrelated declaration

Run `python3 benches/compiler/declaration_edits/measure.py BASE_CARROT CANDIDATE_CARROT`.
The two real compilers check separate packages and caches, alternating run order. Each package contains a chain of
128 direct calls plus an entry point. Every iteration adds or removes an unrelated function at the very beginning,
renumbering all the call targets. Sizes and samples are configurable. The first two iterations prime the caches.

[Five measured pairs on Linux x86-64](linux-x86_64-sample.csv), using Carrot main `e2687c6` versus `d2b8e95e`,
the same Rust debug build, LLVM 23.1.9, one compiler job, dev profile:

- Fresh process after removal: **129 user bodies checked → 0**. After insertion: **130 → 1**.
- Median total command time: **69.62 ms → 56.69 ms** on this run. Median reported body phase alone was
  2.51 ms → 2.83 ms: the cheap artificial bodies take little time to check, and loading/validating their proofs
  is not free. This fixture demonstrates bounded rechecking; it is not a general compile-time speedup claim.

The in-memory counterpart is `cargo bench -p carrot_bench -- query-declaration`. The query tests also inspect the
actual callee IDs and compare changed-signature diagnostics with fresh checks: a count by itself does not prove correctness.
