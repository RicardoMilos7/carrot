# Counted little-endian loads and stores (#2034)

Fixture: `crates/carrot_bench/fixtures/bounded_word_loops.ct`. Build baseline
`78779158` and the candidate with `carrot build --backend llvm fixture.ct -o PROGRAM`
at O0 on x86-64 Linux. Pass `read`, `recent` or `store` to each executable;
`recent` updates one byte immediately before the wide read, exercising partial
store forwarding. Capture the baseline stdout in expected.txt, then run
`python3 crates/carrot_bench/compare_programs.py OLD NEW expected.txt results.json --arg MODE --rounds 13`.
The harness verifies identical output, warms both binaries, and alternates their
order for each pair. The attached CSV records every measured pair.

On this host, medians (3 million 64-bit operations, including process startup)
were 88.99→13.63 ms for read-only loads, 78.77→23.25 ms immediately after a
one-byte store, and 107.56→31.93 ms for scatter stores. These are elapsed times
for the counted-loop fixture, not a whole-application, release or compile-time
speed claim. A separate unconstrained transformation of **already unrolled**
expressions regressed on recent writes and is deliberately **not** enabled.
