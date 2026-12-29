# Browser WebGPU

Issue [#1529](https://github.com/RicardoMilos7/carrot/issues/1529) adds a
WebGPU backend to the [`gpu` package](gpu.md) on the
[`wasm32-browser` target](wasm-browser.md). The desktop backends
are specified in [GPU backends](gpu-backends.md).

## Backend and host

**GW1.** On the browser target, `Backend.Auto` selects `Backend.WebGPU`.
The backend uses the browser's
[`navigator.gpu`](https://www.w3.org/TR/webgpu/#navigator-gpu), not the
native provider. It requires a secure context: serve the app over HTTPS in
production, or from loopback during development. A missing WebGPU API,
null adapter, or rejected device request is an error. Requiring a fallback
adapter is an explicit request; absence of such an adapter is not permission
to select a hardware adapter instead. There is no WebGL, CPU canvas, WASI,
or Node backend in this contract. The browser does not enumerate every
installed GPU. It selects an adapter based on the request, and the reported
adapter information is limited to what the browser exposes.

**GW2.** A GPU-linked build ships its WebGPU shim in the adjacent generated
ES module. The shim uses a reserved entry in the instance's browser function
registry; app code does not install or replace it. The embedder can disable
WebGPU access with `webgpu: false`. The shim exposes only the
operations in its protocol. There is no lookup of arbitrary global objects,
property names, or DOM selectors supplied by the guest. Register a canvas
explicitly in the loader options if the guest needs to present; an offscreen
compute or rendering program does not declare a canvas. Each instance has
its own handle table. Object IDs are not pointers, native handles, or
references that can be transferred to another WebAssembly instance.

## Requests and resource lifetime

**GW3.** WebGPU adapter and device requests, buffer mapping, queue completion,
shader compilation information, and popping a provider error scope can
require browser promises. The guest observes completion cooperatively
(WB5), not through the native task parking in [IO1](io.md#io1-blocking-looking-calls-only-the-task-waits-decision-issue-221).
Do not spin while waiting or try to block the browser main thread.
Return to JavaScript and resume the guest after
completion, or poll on a later animation frame. A pending result can be
consumed once. Rejection, cancellation, and disposal do not produce a
usable handle. WebGPU's adapter/device features and limits come from the
chosen browser adapter and device. An unsupported required feature or
limit must not be silently ignored.

**GW4.** A mapped range does not share the browser's GPU mapping with
WebAssembly linear memory. Reads transfer bytes into guest-owned storage;
writes cross back to the provider before the mapping ends. Mapped views are
borrows of the buffer (GPU4): a view cannot outlive an unmap or a buffer
drop. A mapped buffer is not available for GPU submission. Resource owners
release their owned references; a recorded pass or a submitted command
may retain the underlying resources for as long as WebGPU needs them.
Closing an instance also retires its outstanding host references. The
transport bounds individual request and reply messages to 1 MiB (WB4);
this is not the buffer allocation limit reported by the provider.

A raw handle obtained through the unsafe GPU API is an opaque browser
ID on this target, not a dereferenceable address. If an app explicitly
exports such an ID, JavaScript can resolve it through the same session's
`app.webgpuObject(id)`. This borrows an object, not ownership. Do not
destroy it, change its mapping or command state behind the safe wrapper,
or keep it past the owning resource's lifetime.

## Commands, presentation and errors

**GW5.** The backend uses WebGPU buffers, textures, views and samplers,
bind groups and layouts, WGSL shader modules, compute/render pipelines, and
command encoders. Ending a pass returns its encoder; finishing an encoder
or submitting a command does not wait for GPU completion. Offscreen textures
are persistent until their owners are dropped, including four-sample color and
depth attachments resolved with depth and `rgba16float`. A browser-owned canvas
texture is frame-local. Do not retain it across frames, canvas reconfiguration,
or instance disposal; reacquire it for the next presentation. For canvas
layout and input use the browser, not a native window handle.

**GW6.** A local preflight error and a WebGPU validation error are distinct.
The backend reports the operation and browser message when available, with
the tracked Carrot call location. WGSL diagnostics may supply a separate
shader line and column. An error scope applies to the browser validation
generated inside it, not to an unrelated local preflight failure.
Uncaptured errors and device loss can be reported after the initiating
call returns; issuing a command does not itself prove that it succeeded.
On device loss, discard device-local caches and rebuild resources for a
new device. A replacement device does not make old handles valid again.

## Verification

**GW7.** Run the browser WebGPU harness from a built checkout:

```sh
python3 tests/check_gpu_web.py --carrot target/ci/carrot --require-webgpu
```

Run real Carrot artifacts in a WebGPU-capable browser, including on the
software adapter used in Linux CI. Disabling WebGPU, using a mocked device,
or compiling to WebAssembly without running it is not evidence that the GPU
tests passed. The browser matrix should cover numerical compute readback,
offscreen drawing and textured rendering, canvas presentation, and a
validation failure. The harness reports why the capability probe skipped
if WebGPU is unavailable. The strict `--require-webgpu` run treats that as
a failure. Test the
borrow rule separately with compile-fail fixtures for a mapped view held
across unmap and buffer drop. See the [WebGPU specification](https://www.w3.org/TR/webgpu/)
for host API and validation requirements.
