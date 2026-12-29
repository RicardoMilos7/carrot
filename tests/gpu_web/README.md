# Browser WebGPU conformance (#1529)

Run from the repository root with a built Carrot and a browser-enabled wasm-ld:

```sh
python3 tests/check_gpu_web.py --carrot target/ci/carrot --require-webgpu
```

Set `CARROT_WASM_LD` to an explicit linker and `CHROMIUM` to a Chromium
executable if they are not on the default paths. CI uses the same pinned SDK and
Chrome Headless Shell versions as the browser WebAssembly jobs. The harness
uses a temporary loopback HTTP origin and starts Chromium with explicit
Vulkan/ANGLE SwiftShader flags so no physical GPU is required. These flags are
for isolated tests, not instructions for configuring an everyday browser.
Use `--manual-browser` with an installed browser or `--firefox /path/to/firefox`
with a WebGPU-enabled build. The harness skips only when the independent
capability probe reports that WebGPU or its adapter is absent;
`--require-webgpu` turns that into an error. Test failures are never skips.

- `--probe-only` checks the browser capability without a Carrot compiler.
- `--host-only` also exercises the package's internal JavaScript bridge
  against real WebGPU. This covers shader info and compilation validation,
  error scopes and uncaptured errors, matrix compute, depth ordering, canvas
  presentation and suspension, buffer mapping and cancellation, encoder and
  command ownership, the unsafe raw-object seam and device loss.
- The full run checks the mapped-view lifetime diagnostics and runs a Carrot
  program compiled to `wasm32-browser` in both debug and release. It compares
  GPU matrix multiplication against the official `math` package, renders a
  triangle and an indexed textured quad against the native RGBA8 goldens
  (tolerance one code value per channel), snapshots a presented canvas,
  and checks that invalid WGSL reports both browser and Carrot source lines.
  Both explicit `Backend.WebGPU` and `Backend.Auto` run the same program.
- Additional pages in the first selected profile cover explicit compute
  layouts, queue completion, transfers larger than one WebGPU message,
  including raw versus straight alpha readback and padded texture rows, and
  four-sample depth plus `rgba16float` color with alpha-to-coverage resolve.
- `--profile debug` or `--profile release` selects one compiler profile.

The separate `node crates/carrot_driver/tests/browser_webgpu_loader.mjs`
test exercises loader cancellation and cleanup with an injected mock provider
and a real Wasm entry; it does not substitute for the real browser suite.
