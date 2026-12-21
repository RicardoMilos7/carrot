# Verify Radish in real browsers

Build an optimized checkout compiler with `cargo build --locked --profile ci -p carrot_driver`.
Point `CARROT_WASM_LD` at the Wasm-capable linker and `CHROMIUM` at Chrome or
Chromium, or pass `--chromium`. The [Radish browser workflow](../../.github/workflows/radish-browser.yml)
pins the compiler/linker and browser inputs used in CI.

```sh
python3 tests/check_radish_browser.py --carrot target/ci/carrot --require-webgpu
```

This compiles a real Radish model/update/view program in debug and release.
The fixture passes a 32-child column array by value and checks its rendered
order and scroll extent. Before browser execution, every Wasm function type
must stay within a fixed parameter budget, far below Chromium's 1,000-parameter
limit. This catches accidental flattening of large aggregate arguments.
The browser page checks actual canvas pixels, the default WebGPU path,
explicit Canvas 2D, fallback without a GPU or when an adapter request is
rejected, plus state-preserving fallback after destroying a real WebGPU device. It also checks named DOM
accessibility, pointer/touch and cancellation, controlled editing, IME
preedit vs commit, model-issued focus, a timed effect, submit, wheel
scrolling, resize at DPR 2, independent simultaneous mounts, and teardown. Browser events in the automated
fixture are synthesized; that verifies the host's mappings, not behavior
of a particular physical touch or keyboard/IME device.

Use `--profile debug` to run a single build, or `--host-only` for the real DOM
with a deliberately mocked guest (not app conformance). `--firefox /path/to/firefox`
allows running the same real app under Firefox; without WebGPU it reports
only Canvas 2D results and is not counted as coverage for WebGPU. For a
manual check (including Safari, where a native install is needed), pass
`--manual-browser` and open each printed loopback URL in the installed
browser. Add `--require-webgpu` if testing a browser configuration which
must support WebGPU.

The full website gallery can be verified separately after building the
Astro site with a non-root `CARROT_SITE_BASE` (for example
`CARROT_SITE_BASE=/carrot/nightly/`). This opens the generated HTML in a real
browser, starts every migrated live app in Canvas 2D, checks canvas pixels,
and verifies controls in each app plus counter stop and restart:

```sh
python3 tests/check_radish_browser.py --site-only \
  --site-dir website/dist --site-base /carrot/nightly/
```

Add `--require-webgpu` to also start the counter and asset studio in Auto
and verify their live WebGPU rendering paths and interaction.

Manual checks still recommended: native screen-reader traversal with
VoiceOver or NVDA, installation-specific IME and on-screen keyboards,
hardware GPU and external monitor density changes. Record the browser
version, OS, renderer displayed by the live preview, and any unexpected
behavior. Do not report the HTML accessibility bridge as hardware- or
screen-reader-tested on the strength of the headless automation alone.
