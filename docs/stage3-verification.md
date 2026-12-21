# Stage 3 implementation and verification

This branch tracks the 33 open subissues of #253 as of 21 December 2026,
excluding the HTTP web framework (#664) and its descendants. HTTP mocks
(#614) use the existing server and do not implement a web framework.

## Run the checks

Set `CARROT_PACKAGES` to this checkout's `packages` directory if the compiler
was installed with a different package tree. Use the same compiler and
package tree for both sides of any performance comparison.

```sh
export CARROT_PACKAGES="$PWD/packages"
carrot test --offline --lib packages/state_machine
carrot test --offline --lib packages/cron
carrot test --offline --lib packages/test_support
carrot test --offline --lib packages/math signal
carrot test --offline --lib packages/jsonrpc
carrot test --offline --lib packages/httpmock
carrot test --offline --lib tests/stage3_formats
```

The existing source-test and conformance suites discover package tests and
`tests/` fixtures. The structured format job additionally runs bounded
native Linux instrumentation. A cross-target `carrot check --tests` only
checks source and types; it is not evidence that a device or SDK worked on
that platform.

## Not covered by portable checks

- Use the bindings' native smoke programs and the versions listed in their
  READMEs. Real display/audio hardware, GPU paths, native Windows/macOS
  library loading, and optional system-library symbols require separate runs.
- Linux io_uring may reject setup in a restricted container. A clean refusal
  validates the unsupported path, not ring submissions on a real kernel.
- USB mock transport, BLE advertising fixtures, PTY tests, and CPU feature
  probes do not establish device support across every host or permissions setup.
- Release package staging was compared serial vs. parallel with a small
  fixture build; no release was triggered. CTLIB improvements in
  [the benchmark notes](compiler-performance-ctlib.md) measure the write
  phase and its peak memory, not total build time.

## Subissue map

This map records where each in-scope issue is covered. It is not a claim that
every native backend or every proposed extension is complete.

| Issue | Package or fixture | What to verify |
| --- | --- | --- |
| #554 | `email` | MIME, implicit TLS and STARTTLS, and SMTP auth on loopback; legacy address groups remain unsupported. |
| #555 | `mqtt` | MQTT 3.1.1/5, QoS flows and local TCP/TLS/WebSocket fixtures; sessions are in memory and WebSocket-over-TLS remains unavailable. |
| #603 | `db`, `examples/db-migrate` | Existing typed queries, row decoding and versioned migrations; raw SQL schema snapshots are a later step. |
| #608 | `std.testing`, `test_support` | Reflected input shrinking, saved seed replay, and model traces. |
| #610 | `test_support`, existing snapshot runner | Structured JSON redaction and YAML projection use the existing file/inline, review and CI modes. |
| #612 | `tests/stage3_formats` | Representative typed JSON/TOML/CBOR/MessagePack round trips; scheduled instrumentation is Linux-only and does not cover every parser. |
| #614 | `httpmock` | Local request matching, count expectations, and binary fixtures. |
| #629 | `math.signal` | Stable statistics and mixed-radix/transforms against an independent fixture. |
| #1296–#1301 | `raylib`, `sdl3`, `miniaudio`, `box2d`, `lua`, `glfw` | Native ownership and selected headless fixtures; check each package's README for missing APIs, actual desktop-device runs, and version requirements. |
| #1302–#1308 | `units`, `geometry`, `graph`, `dataframe`, `probabilistic`, `charts`, `cron` | Known-answer fixtures, dimension compile errors, stable SVG/CSV, and DST/fake-clock tests. |
| #1310–#1313 | `geo`, `jsonrpc`, `state_machine`, `color` | Geographic projections, typed transitions and escaped DOT, color conversions, and RPC framing; JSON-RPC batches remain unsupported. |
| #1344–#1347 | `iouring`, `usb`, `bluetooth`, `serial` | Native Linux support varies by device/transport; see the per-package specs and fixtures. BlueZ is Linux-only; USB hotplug and isochronous support are not covered. |
| #1349 | `cpu` | OS-sourced feature/topology records; native CPUID/XGETBV and some OS identity features remain open. |
| #1352 | `blas` | Checked BLAS/LAPACK and Linux Netlib fixtures; borrowed views and other vendor/runtime verification are not complete. |
| #1353 | `zerocopy` | Linux sendfile, copy range, reflink, splice and tee; portable buffering where the contract permits it. Native Windows/macOS transfers and kernel/filesystem support need separate validation. |
| #1354 | `affinity` | Linux pinning and NUMA placement, Windows group and macOS hint APIs; scheduler-worker policy remains open. |
