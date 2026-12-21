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
  [the benchmark notes](compiler-performance-ctlib.md) measure writes
  and cache-merge comparisons, including peak memory, not total build time.

## Native verification handoff

Build or install the compiler from the same commit, then set
`CARROT_PACKAGES` as shown above. Record the OS, compiler SHA, and whether each
live case actually ran. Use a disposable test peripheral, never an input or
storage device you depend on.

- **Linux io_uring:** run `python3 tests/check_iouring.py --carrot /path/to/carrot`
  on a Linux kernel where io_uring is already allowed. The program identifies
  skips per operation; a policy skip is not a pass. The read benchmark only
  prints timing rows after all samples completed.
- **Bluetooth:** follow [Windows WinRT](../packages/bluetooth/winrt.md) or
  [macOS CoreBluetooth](../packages/bluetooth/corebluetooth.md) for native scan,
  GATT, and callback tests. The default fixture never starts pairing. Use the
  Mac app’s own peripheral UUID, not the address used on Linux or Windows.
- **USB and serial:** use the explicitly selected test peripheral documented in
  the [USB guide](../packages/usb/README.md), or a loopback/virtual port pair
  from the [serial guide](../packages/serial/README.md).
- **Native numeric libraries:** run `python3 tests/check_blas.py --carrot /path/to/carrot`
  with a locally installed LP64 CBLAS/LAPACKE pair, or its documented
  Accelerate-only mode, and report which provider actually ran.

## Issue closeout

The draft proposes closing issues whose scoped behavior and acceptance
fixtures are present, subject to normal CI and review before merge. A
package can be usable without meeting every requirement of its issue.
The following issues are tracked by the draft but are not auto-closed:

| Issue | Remaining requirement or decision |
| --- | --- |
| #612 | The compiler already supplies the general byte-target API and runner described in `spec/fuzz.md`. This Stage 3 work adds structured instrumented targets and deterministic format fixtures; the complete direct format-parser coverage proposed by the issue is not present. |
| #1296, #1297, #1299, #1301 | Pinned C ABI checks passed in Linux, macOS, and Windows native jobs at `c9180369`, with extended Windows checks at `5188000` and [all four native Linux ARM64 layouts](https://github.com/RicardoMilos7/carrot/actions/runs/50825318956/job/156858469276) at `a12956c`. Linux x86-64 headless tests passed under ASan/UBSan with leak detection disabled. The hosted leak gate reported allocations after unloading Mesa in the raylib window fixture. The revised fixture keeps the DRI driver mapped, preserves leak detection, and adds a native C comparison. Pinned Box2D and GLFW headless C-versus-Carrot checks passed on Linux in both profiles; the same checks now run on macOS and Windows. The latest hosted leak run and native Intel macOS and Windows ARM64 results remain outstanding. |
| #1298 | Owned block decoders, bounded playback, routed native effect graphs, and opt-in upstream raw bindings are implemented. A compiler-checked literal can select one channel of a fixed input frame with an optional sign inversion. It lowers to a plan rather than a callable, and passed real Linux Null playback in debug and release. The Windows checker now builds the pinned bridge and requires playback and exact teardown in both profiles rather than checking layout alone. Windows and macOS results for the latest bridge remain outstanding. General realtime closures are not supported. |
| #1345 | The default dynamic libusb provider and optional generated, linked libusb path passed native mock tests. The Linux `dummy_hcd/g_zero` gate requires exact port-route verification before opening and refuses physical devices. A separate disposable hosted check provisions the virtual gadget only on kernels that supply both modules and have no existing controller. Live emulator and hardware acceptance remain outstanding. |
| #1346 | Portable scan, GATT discovery/read/write, transport limits, and provider-specific notifications are implemented on BlueZ, WinRT, and CoreBluetooth. Native WinRT registrations stay on their MTA, and local BlueZ close never disconnects the shared device. Linux portable open adopts an existing resolved link. Both profiles build the isolated `btvirt` exchange, which now drives the portable client on a verified private bus. Live virtual HCI and native radio checks remain outstanding. |
| #1349 | Real Intel/AMD registers, Apple M1 Pro/Graviton3 OS reports, and AWS-measured ARM capability fixtures are present. [Native Linux ARM64 CI](https://github.com/RicardoMilos7/carrot/actions/runs/50825318956/job/156858469276) passed the strict CPU/affinity checks and recorded raw HWCAP in its step summary at `a12956c`. A public-PR check now requires native Windows ARM64 and Intel macOS CPU evidence; results on those runners remain outstanding. |
| #1352 | Real OpenBLAS/LAPACKE passed on Linux, macOS ARM64, and Windows x64 at `c9180369`. On [macOS CI at `a12956c`](https://github.com/RicardoMilos7/carrot/actions/runs/50825318956/job/156858470442), Accelerate CBLAS/LAPACK passed 26 fixtures per profile and OpenBLAS/LAPACKE passed 27 per profile, with none skipped. The opt-in Linux link-time LP64 adapter passed native numerical and executable-link checks. The same companion now links OpenBLAS on macOS and Windows, with both architectures cross-checked and native execution scheduled in CI. Accelerate remains dynamic with its separate ABI. Shape errors remain recoverable. |
| #1353 | Native Windows file-range and loopback tests passed at `5188000`. Scoped helpers park file ranges, native clones, Windows extent checks, file-backed Linux splice, and native Linux/Darwin socket send attempts. Linux debug and release each passed 31 fixtures, including modeled Darwin partial socket progress and a Windows extent planner that preserves the confirmed prefix on native refusal. The updated caller type-checked on Windows x64/ARM64; Darwin linker-input audits passed on both architectures. macOS intentionally buffers arbitrary file ranges because the whole-file native API does not enforce the caller’s range. Native runtime acceptance of the revised macOS and Windows paths remains outstanding. |
| #1354 | Windows x64 CI verified hard pinning, CPU Sets, group APIs, and NUMA stripe residency at `c9180369`; macOS reported the documented unsupported cases. [Native Linux ARM64 CI](https://github.com/RicardoMilos7/carrot/actions/runs/50825318956/job/156858469276) verified single-node residency, hard pinning, binding, interleave policy, and release at `a12956c`. Linux now reports the calling thread's allowed memory-node mask. Windows multi-group and Linux multi-node hardware checks remain outstanding. |

## Subissue map

This map records where each in-scope issue is covered. It is not a claim that
every native backend or every proposed extension is complete.

| Issue | Package or fixture | What to verify |
| --- | --- | --- |
| #554 | `email` | MIME, implicit TLS and STARTTLS, SMTP auth on loopback, and bounded modern RFC 5322 mailbox and group parsing. Includes typed threading and Reply-To headers. Obsolete routes and raw folded input are rejected. |
| #555 | `mqtt` | MQTT 3.1.1/5, QoS flows and local TCP, TLS, WS and verified WSS fixtures. Caller-owned checkpoints restore validated in-flight state across restarts, including MQTT 5 request/reply, Will, subscription metadata, and broker-assigned client IDs. |
| #603 | `db`, `examples/db-migrate` | Typed queries, row decoding, versioned migrations, deterministic snapshots, and compile-time SQL name checking. Aliased joins, bound ON predicates, and portable BETWEEN/IN/LIKE name checks. SQLite is fixture-verified end to end. |
| #608 | `std.testing`, `test_support` | Reflected input shrinking, full-width saved seed replay, custom typed-list helpers and Unicode-safe shrinking, exact model trace replay, and bounded stateful reduction. |
| #610 | `test_support`, existing snapshot runner | Structured JSON and YAML redaction with file/inline, review and CI modes. Mismatch previews use the official bundled `diff` package, without an installed copy or external helper. |
| #612 | `tests/stage3_formats` | Structured JSON/TOML/YAML/XML/CSV/INI/CBOR/MessagePack/Bincode round trips; normal tests include 64 deterministic typed cases and bounded independently written byte fixtures. Scheduled instrumentation is Linux-only and targets structured values. |
| #614 | `httpmock` | Request matching, exact counts, explicitly forbidden requests, and binary fixtures with atomic no-clobber saves. |
| #629 | `math.signal` | Stable statistics, extreme finite quantiles and Pearson correlation, NaN handling, scaled least squares for extreme magnitudes, and forward/inverse real Fourier transforms against independent fixtures. |
| #1296 | `raylib` | Safe resource lifetime, input/window recreation, owned PCM16 sound controls, scoped 3D drawing, and headless crop with owned PNG bytes matched to the upstream C reference. Linux Xvfb software-GL and native-header ABI checks passed. |
| #1297 | `sdl3` | Owned window, rendering, events and audio; text and IME through a Linux dummy driver. The dummy renderer checks every pixel of a sprite-region draw and owned readback. Native desktop IME is not verified. |
| #1298 | `miniaudio` | Native bounded PCM conversion/filters, owned WAV/FLAC block decoding with rewind, and null-device capture. Linux matched 148 C layout entries and exact teardown in both profiles; an earlier Null teardown passed AddressSanitizer and LeakSanitizer in Linux CI, which now also exercises decoder ownership. The native callback consumes bounded fixed-buffer playback streams and fills underrun silence; arbitrary realtime Carrot closures are not supported. Separate caller-thread effect chains preserve filter and delay state across blocks. The optional libFLAC bridge was checked for mono/stereo round-trips and finalized STREAMINFO on Linux. |
| #1299 | `box2d` | Scoped physics world, filtered sensors and rays, typed hinge/slide joints, impact events, and checked capsules, segments, and convex hulls against native Linux C reference fixtures. |
| #1300 | `lua` | Named typed calls, source labels in syntax errors and tracebacks, and panic containment in explicitly isolated Carrot workers. `bash packages/lua/tests/verify_native.sh --sanitize address-leak` passed native Lua 5.4 debug/release and exact allocator teardown under ASan and LSan in [Linux CI](https://github.com/RicardoMilos7/carrot/actions/runs/50808930700/job/156801897339). |
| #1301 | `glfw` | Scoped native resources, a Vulkan surface exercised with Linux Xvfb/lavapipe and validation enabled, explicit OpenGL contexts checked with pixel readback on Xvfb/Mesa, and copied monitor modes matched against a native C fixture on GLFW Null. |
| #1302 | `units` | Defined SI dimensions, named-scale conversion, exact parse/format tests, and dimension compile errors. |
| #1303 | `geometry` | Owned polygons, 2D and 3D mixed predicates, and deterministic k-nearest search across three spatial indexes. |
| #1304 | `graph` | Seeded weighted/unweighted graphs and an independent negative-edge Bellman–Ford oracle. |
| #1305 | `dataframe` | Type-checked schemas and exact CSV/JSON goldens, including stable mixed-column sorting, compound grouping, exact finite float join/group keys, and a compile-fail control. |
| #1306 | `probabilistic` | Independent hash and register goldens; seeded error and merge controls. |
| #1307 | `charts` | Fixed SVG goldens, narrow/extreme domains, and bounded legend layout. |
| #1308 | `cron` | Clock-driven scheduling, exact offset regimes and DST overlap/gap tests. |
| #1310 | `geo` | WGS84 and explicit spherical distances, antimeridian and shared-zone UTM projection against PROJ fixtures. |
| #1311 | `jsonrpc` | Bounded batches, atomic client-side preparation, real stdio and same-process Linux pipe framing, errors, truncation, and notification-only silence. |
| #1312 | `state_machine` | Typed transitions, stable escaped DOT and compile-time exhaustiveness. |
| #1313 | `color` | Modern literal CSS color spaces, independent reference controls, and linear-light composition and contrast on a known canvas. |
| #1344 | `iouring` | Owned positional, vectored and fixed buffers, TCP accept/connect/send/receive and message I/O, directory-relative open/statx, sparse registered file tables with direct OPEN/CLOSE and single-shot polling, eventfd detach, linked timers and cancellation, optional SQPOLL, and a single-CQE unsafe escape hatch. The development container denied ring setup; Linux GitHub Actions passed all 45 tests in both profiles without live-policy skips, including IPv6, SQPOLL, and cooperative eventfd waits. |
| #1345 | `usb` | Recorded USB keyboard, storage and composite descriptors; localized string language lists, hotplug, owned isochronous transfers, parked device open/configuration/interface calls and driver restoration tested with a native libusb mock, not hardware. |
| #1346 | `bluetooth` | Portable task-parking LE scan and owned GATT discovery/read/write preserve native identities across BlueZ, WinRT, and CoreBluetooth. Linux mock tests exercise duplicate identities, handle ownership, and one-worker task parking. Native radios and peripherals remain unverified. |
| #1347 | `serial` | Linux custom baud readback, both-way PTY I/O and a parked one-worker read. Physical loopback and Windows virtual ports are opt-in. |
| #1349 | `cpu` | Native x86 CPUID/XGETBV and OS topology/identity checks, plus a shared process-wide feature mask for dispatch. Checked cache totals keep uncertain multiplicities unknown; Apple silicon recognizes whole-tier L2 caches, and the Win64 decoder rejects overlapping group masks. Linux ARM64 now reports individual logical-core identities without mislabeling a heterogeneous machine as a single core type. |
| #1352 | `blas` | Borrowed array/list matrix windows, in-place inversion and determinant, and immutable validated factors. Netlib and OpenBLAS with LAPACKE were verified on Linux. See the native macOS and Windows evidence above. |
| #1353 | `zerocopy` | Linux sendfile, copy range, reflink, splice and tee, plus Darwin clone and partial-progress sendfile. Windows overlapped send and extent copies were cross-checked. Linux verified worker parking and no expired fallback replay; a loopback fixture also verified Darwin’s retry and fallback rules against modeled short sends. Real Darwin sendfile and the updated native Windows behavior were not run. |
| #1354 | `affinity` | Linux pinning and NUMA placement, Windows group APIs, per-node physical memory counts where available, online-node-aligned Linux distance snapshots, and macOS hints; startup worker pinning is implemented on Linux and Windows. Live dedicated thread handles support affinity on Linux and Windows; pooled jobs do not. Optional Windows firmware distances are returned only with a validated node mapping. Win64 optional CPU Set preferences map groups and opaque IDs one-to-one, without editing hard masks. Win64 advisory NUMA stripes use dynamically resolved VirtualAlloc2; deterministic split/replace failure and ownership checks run everywhere, and Windows has a contiguous grow/failure smoke test. Strict Windows physical interleave and macOS hard affinity are unsupported. |
