# Use tnoodle-rs from Carrot

Generate a seeded 3×3 scramble, render it, and manipulate a real cube state
using the published [tnoodle-rs 0.1.1](https://crates.io/crates/tnoodle-rs/0.1.1).
There is no handwritten Rust facade. Carrot generates the native shim and
checked methods from the crate's public API. The example uses its licensed
library as an external dependency, not vendored source.

With Carrot, Cargo, Rust 1.100.0, curl and a native linker installed, run here:

```sh
carrot fetch . --locked
carrot run . --release --locked --offline
```

All assertions should pass and two scramble lines should print. The seed
`carrot` begins with `B2 F2 L U2 L2`. Open `src/main.ct` in your Carrot
editor after this first build: complete methods on `three.`, hover over
`generate_seeded_scramble`, or go to its generated signature and Rust source.

The manifest and locks are already supplied. To add the same dependency to
your own project, set `[rust] toolchain = "1.100.0"` in `carrot.toml`, then run:

```sh
carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1"
```

The example lock has pins for Linux and Windows on x86-64/ARM64 and macOS
on ARM64. Pins are not a claim that the executable was run on all five.
