# A Carrot app backed by Axum

This loopback demo calls a generated `num_cpus` binding directly and links a
small Rust facade that owns Axum's asynchronous HTTP server. The facade calls
back into a Carrot C export to enforce the post's UTF-8 byte limits. No
subprocess is used to validate requests.

With Carrot, curl, and the pinned Rust 1.100.0 toolchain installed:

```sh
python3 examples/foreign-social/check_axum.py --carrot ./target/ci/carrot
```

The check requires network access on the first fetch unless you already
have the matching archives. It starts the resulting executable on loopback,
checks health and an empty feed, submits and reads back a Unicode post, and
verifies error handling for empty and oversized input. Axum 0.8.6 and its
dependencies are pinned in the facade's Cargo.lock, and the direct
`num_cpus` graph is pinned in carrot.foreign.lock.

The public crate API is not the same as the C ABI: plain C-compatible Rust
signatures are bound automatically, but Axum's generic router and Rust
futures remain on the Rust side. See the [interop specification](../../../spec/rust-interop.md)
for the supported boundary. These lock entries cover six native targets;
the example has been compiled and exercised on Linux x86-64.
