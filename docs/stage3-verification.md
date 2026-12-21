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
python3 tests/check_blas.py --carrot "$(command -v carrot)"
```

The existing source-test and conformance suites discover package tests and
`tests/` fixtures. The structured format job additionally runs bounded
native Linux instrumentation. A cross-target `carrot check --tests` only
checks source and types; it is not evidence that a device or SDK worked on
that platform. The BLAS gate needs a native LP64 CBLAS and LAPACKE provider;
it reports a failure if an oracle test does not run.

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
| #554 | `email` | MIME, implicit TLS and STARTTLS, and SMTP auth on loopback; modern mailbox comments and IPv4/IPv6 literals are supported, but legacy address groups remain unsupported. |
| #555 | `mqtt` | MQTT 3.1.1/5, QoS flows and local TCP/TLS/WebSocket fixtures; caller-owned checkpoints restore validated in-flight state across restarts; verified TLS over WebSocket passes loopback; crash-atomic application coordination remains outside the client. |
| #603 | `db`, `examples/db-migrate` | Existing typed queries, row decoding and versioned migrations; the migration CLI captures a deterministic schema snapshot; SQLite catalog capture is fixture-verified. |
| #608 | `std.testing`, `test_support` | Reflected input shrinking, saved seed replay, exact trace replay, and bounded stateful reduction. |
| #610 | `test_support`, existing snapshot runner | Structured JSON and YAML redaction use the existing file/inline, review and CI modes. |
| #612 | `tests/stage3_formats` | Representative typed JSON/TOML/YAML/XML/CSV/INI/CBOR/MessagePack/Bincode round trips; scheduled instrumentation is Linux-only and does not cover every parser. |
| #614 | `httpmock` | Local matching, exact counts, and binary fixtures with atomic no-clobber saves. |
| #629 | `math.signal` | Stable statistics, extreme-range Pearson correlation, and Fourier transforms against independent fixtures. |
| #1296–#1301 | `raylib`, `sdl3`, `miniaudio`, `box2d`, `lua`, `glfw` | Native ownership fixtures now include scoped GLFW Vulkan surfaces, miniaudio null capture, and filtered Box2D sensors. Lua named function calls use the protected Lua boundary. Read per-package APIs for physical-device and native-OS limits. |
| #1302–#1308 | `units`, `geometry`, `graph`, `dataframe`, `probabilistic`, `charts`, `cron` | Known-answer fixtures, dimension compile errors, stable SVG/CSV, and DST/fake-clock tests. |
| #1310–#1313 | `geo`, `jsonrpc`, `state_machine`, `color` | Geographic projections, typed transitions and escaped DOT, color conversions, and bounded JSON-RPC batches over actual stdio pipes, including notification-only silence. |
| #1344–#1347 | `iouring`, `usb`, `bluetooth`, `serial` | Native Linux support varies by device/transport; see the per-package specs and fixtures. BlueZ is Linux-only; USB hotplug and owned asynchronous isochronous transfers are exercised with a libusb mock, not real hardware. |
| #1349 | `cpu` | OS-sourced feature/topology records; native CPUID/XGETBV and some OS identity features remain open. |
| #1352 | `blas` | Borrowed strided matrices with shared GEMM and Cholesky kernels; Netlib and OpenBLAS with separate LAPACKE are verified on Linux; other native hosts remain open. |
| #1353 | `zerocopy` | Linux sendfile, copy range, reflink, splice and tee; portable buffering where the contract permits it. Opt-in macOS metadata-preserving clone is cross-checked, not run; other native Windows/macOS transfers still need work. |
| #1354 | `affinity` | Linux pinning and NUMA placement, Windows group and macOS hint APIs; scheduler-worker policy remains open. |
