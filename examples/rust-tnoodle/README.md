# Use tnoodle-rs from Carrot

Generate a seeded 3×3 scramble, render it, and manipulate a real cube state
using the published [tnoodle-rs 0.1.1](https://crates.io/crates/tnoodle-rs/0.1.1).
There is no handwritten Rust facade. Carrot generates the native shim and
checked methods from the crate's public API. The example uses its licensed
library as an external dependency, not vendored source.

With Carrot, Cargo, Rust 1.100.0, curl and a native linker installed, run here:

```sh
carrot fetch . --locked
carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1" --offline
carrot run . --release --locked --offline
```

All assertions should pass and two scramble lines should print. The seed
`carrot` begins with `B2 F2 L U2 L2`. Open `src/main.ct` in your Carrot
editor as soon as the add succeeds, before running the application: complete
methods on `three.`, hover over `generate_seeded_scramble`, or go to its
generated signature and Rust source.

The manifest and locks are already supplied. To add the same dependency to
your own project, set `[rust] toolchain = "1.100.0"` in `carrot.toml`, then run:

```sh
carrot add tnoodle --foreign crates --package tnoodle-rs --version "=0.1.1"
```

The explicit add generates the typed binding immediately without building
your application. It runs Cargo rustdoc against verified crate inputs, so
only add crates you trust: build scripts and procedural macros may execute.

The example lock has pins for Linux and Windows on x86-64/ARM64 and macOS
on ARM64. Pins are not a claim that the executable was run on all five.

## Verify the editor and native binding together

From the repository root, run the same locked native program and stdio LSP
probes as the public foreign-dependencies CI jobs:

```sh
python3 tests/foreign/check_tnoodle.py --carrot target/ci/carrot --locked-example
```

This fetches the published crates for the current host and runs the rest
offline. To prohibit downloads even at fetch time, pass `--offline-cache`
with the `target/carrot/foreign/v1/crates-artifacts` directory from an
earlier fetch. Omit `--locked-example` to test adding the registry
dependency to a new manifest instead of using the example's pins.
