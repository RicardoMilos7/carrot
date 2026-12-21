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
