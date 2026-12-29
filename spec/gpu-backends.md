# GPU backends and native provider

Issues #625, #1351, #2116. See [GPU API](gpu.md) for user-facing behavior.

**GB1 - one ABI.** The native provider is the workspace crate
`crates/carrot_gpu_provider`, which implements the wgpu-native compatible C
ABI directly on the Rust `wgpu` crate (31.0.1) instead of shipping the
prebuilt [wgpu-native v29.0.1.1](https://github.com/gfx-rs/wgpu-native/releases/tag/v29.0.1.1)
binary. Existing C symbols, numeric enum values, structures and library
names stay unchanged; missing capabilities are additive extensions in the
headers under [packages/gpu/native](../packages/gpu/native/README.md), whose
base provenance and licenses are documented there. `wgpuGetVersion()` keeps
reporting the compatible 29.0.1.1 ABI. No driver or network is needed to
compile an ordinary Carrot program. Building the provider needs a Rust
toolchain and the workspace dependencies; the optional
[installer](../packages/gpu/tools/provider.py) runs
`cargo rustc --release -p carrot_gpu_provider` and copies the resulting
library (no download). An explicit `CARROT_WGPU_LIBRARY` overrides normal
lookup. Set it to the absolute path of a trusted library. Otherwise use
libwgpu_native.so, libwgpu_native.dylib or wgpu_native.dll. Missing
libraries, missing entry points and incompatible version numbers are errors
when opening the instance. The module stays loaded for the process lifetime,
not the lifetime of a particular instance.

The installer builds the host provider by default and, with
`--target <triple>`, cross-builds the mobile targets (cdylib for Android,
staticlib for iOS). Installing the same target again changes nothing; a
different file in the way is an error, not overwritten.

| Target | File | How an app carries it |
| --- | --- | --- |
| `aarch64-linux-android`, `x86_64-linux-android` | `libwgpu_native.so` | Under `lib/<abi>/` in the APK |
| `aarch64-apple-ios`, `aarch64-apple-ios-sim` | `libwgpu_native.a` | Linked into the executable |

On Android the lookup asks the app's own linker namespace for
`libwgpu_native.so`. On iOS the entry points are looked up in the process
itself, because an app cannot carry a loose dynamic library. Link the archive
with `-force_load <file> -Wl,-export_dynamic` and the Metal, QuartzCore,
Foundation and CoreFoundation frameworks: nothing names the entry points at
link time, so an ordinary link would drop them. `radish build` does both from
`[mobile].wgpu`, a directory inside the project that holds
`<triple>/libwgpu_native.so` or `.a`. It checks the file's kind and
architecture, and a missing file is a build error that names the installer.

**GB2 - binding boundary.** Run
`python3 packages/gpu/tools/bindgen.py --carrot target/ci/carrot --check`
on Linux x86-64. `carrot bindgen` processes both `wgpu.h` and `webgpu.h`
and emits the checked-in `src/wgpu_bindings.ct` (records, unions, packed
layouts, constants and C function-pointer types). The golden is a digest of
the complete generated module (use `--raw /tmp/wgpu.ct` to inspect it), plus
the generated private dispatch table `src/wgpu_procs.ct`. The pure-Carrot
bridge in `src/ffi.ct` resolves the `wgpu*` procedure pointers with platform
loader calls, fills native descriptors and owns callback storage. The
headers keep every v29 declaration unchanged and append only the Carrot
extensions: runtime memory hints, ray-query acceleration structures (BLAS,
TLAS, build entries, acceleration-structure bindings) and the additional
BLAS/TLAS buffer-usage bits. The provider generates its Rust bindings from
the same headers in `crates/carrot_gpu_provider`. The public resource,
descriptor, error, and task-parking interfaces are Carrot. Importing the
official package builds ordinary Carrot sources; no C shim,
compiler-embedded object or package-specific native build hook is used.

**GB3 — selection.** `Instance.new(backend)` restricts the native instance to
the selected backend. A forced backend never silently selects another one.
`enumerate_adapters()` returns all adapters exposed by the instance. Auto
tries hardware before software, retaining the first software candidate if
no hardware exists. Within this policy its backend order is:

| Target | Auto order | Native presentation |
| --- | --- | --- |
| Linux | Vulkan, GL | Xlib, XCB, Wayland |
| Windows | Dx12, Vulkan, GL | HWND |
| macOS | Metal, Vulkan, GL | CAMetalLayer |
| Android | Vulkan, GL | ANativeWindow |
| iOS | Metal | CAMetalLayer |

Only backends compiled into the installed provider can be selected. A Vulkan
translation layer alone does not add Vulkan to a Metal-only build. GL includes
OpenGL ES where exposed by the provider. For the WebAssembly target, see
[Browser WebGPU](gpu-webgpu.md); these rules describe native targets.

**GB4 — capabilities.** Prefer high performance by default; `Power.Low` requests
low power. An explicit fallback request requires a software adapter. A CPU
driver such as lavapipe is still a real WebGPU adapter: no CPU renderer is
substituted inside this package. The default feature request is empty.
Applications query capabilities at run time, not from platform names.

| Backend | Baseline in the shared test | Examples of conditional capabilities |
| --- | --- | --- |
| Vulkan | WGSL compute, storage buffers, RGBA8 render, staging | Timestamp queries, f16, BC, depth-clip control, ray queries |
| Metal | Same, on a Metal-capable host | Timestamp queries, f16, BC, filterable float32, ray queries |
| Dx12 | Same, on a compatible adapter or WARP | Timestamp queries, f16, BC, depth-clip control, ray queries with DXC |
| GL | Same on a compute-capable driver | Entry points and extensions depend on the GL/GLES context |

The table is not a guarantee of any optional feature, driver or hardware.
`Adapter.features()` reports availability; `Device.features()` reports the
enabled subset. Limits cover buffer and storage binding size, maximum 2D
dimension, bind groups, workgroups per dimension and invocations per
workgroup. A requested larger buffer limit is checked against the adapter.
Indirect commands keep the provider's indirect-call validation flag enabled
in all profiles. Query `indirect_first_instance` before requesting nonzero
first-instance values. `Features.ray_query` maps to `wgpu`'s experimental
ray-query feature (`WGPUNativeFeature_RayQuery`, enabled through the device's
experimental-feature token when requested). Adapters expose it when the
backend and driver can accelerate acceleration structures and shader ray
queries; `Adapter.supports_ray_query()` and `Device.supports_ray_query()`
report availability and enabled state, and requesting the feature on an
unsupported adapter returns an error. Acceleration-structure and memory-hint
extensions are additive parts of the same provider C ABI; see
[GPU API](gpu.md) GPU4 and GPU4b. Use the unsafe extension boundary for
native capabilities the wrapped API does not expose.

**GB5 - asynchronous operations.** The native provider invokes adapter/device
request and error-scope callbacks inline. Requests and enumeration run off
the calling worker. Map and queue-completion callbacks run as the device is
polled. Callback jobs retain their inputs on the heap until both the caller
and the callback have relinquished them. A nonblocking poll first handles
immediate completions. A pending operation parks only the calling task
(IO1); a `blocking` extern (IO4) does the potentially blocking work on the
reactor helper pool. There is no timer loop or dedicated thread per request.
No view or pointer into a parked task's stack is handed to an asynchronous
callback. The device retains its
instance and adapter; every child retains the device context, including the
callback messages. Build-profile debug assertions enable native debugging
and validation flags by default. On Android they enable validation alone: the
debugging flag marks shaders with a source language that older Vulkan drivers,
the emulator's among them, do not accept. Layers still need to be installed by the
host. Message text is copied, bounded and UTF-8 aligned before callback return.

**GB6 — window handles.** Pass a real Win32 HWND/HINSTANCE pair, Xlib display
and XID, XCB connection and XID, or Wayland display and wl_surface through
`Device.surface`. On macOS and iOS call `Device.metal_surface` with the view's
active CAMetalLayer, not its NSView or UIView address. On Android call
`Device.android_surface` with the ANativeWindow. A null handle is an error on
every platform, and so is a call for another platform's window. On Apple systems an
object that is not a CAMetalLayer is refused before the provider sees it.
The surface takes its own reference to the layer or the ANativeWindow and gives
it back after the provider's surface is gone, so the object cannot be freed
under a live surface. That does not keep it usable: on Android, drop the
surface before `surfaceDestroyed` (or `onNativeWindowDestroyed`) returns, and
create another for the next window. When an iOS app enters the background,
resize to zero, and resize back when it returns. Keep a display and a desktop
window alive and obey the host thread restrictions until the surface drops. Never
pass mock or synthetic handles. Capability selection prefers non-sRGB BGRA8
or RGBA8 and FIFO where available. For an sRGB-only surface the blit shader
undoes the transfer function before hardware encoding. A minimized surface
is unconfigured until a nonzero resize.

**GB7 — extensions.** `unsafe { owner.raw_handle() }` borrows the provider handle;
it does not transfer a reference. Users of native extensions must not release
it, outlive its owner, change mapping or command state behind the wrapper, or
violate WebGPU synchronization. The `timestamp_period` extension demonstrates
this escape hatch on a live queue. Raw API misuse, invalid external handles
or fatal provider/driver failures cannot be recovered by Carrot validation.

**GB8 — matrix.** With a local compiler in `target/ci`:

```sh
export CARROT_WGPU_LIBRARY="$(python3 packages/gpu/tools/provider.py target/wgpu)"
python3 tests/check_gpu.py
python3 tests/check_gpu_backends.py
```

The latter checks generated bindings on the canonical target, missing-runtime
diagnostics, the same backend matrix, and BGRA/sRGB blits using real offscreen
attachments. It also injects timeout and occlusion statuses and the
device-lost callback to check recovery without deliberately resetting
hardware. Test ordinary and forced
software selection separately. On Linux CI require the Vulkan software path
with `--require-backend Vulkan --require-software` and Mesa's lavapipe ICD.
On Windows use a compatible Direct3D/WARP adapter; on macOS use the available
Metal device. `--allow-no-adapter` is reserved for runners with a working
provider but no exposed adapters. Missing backends report a reason. Missing
libraries, validation failures, rejected device requests and incorrect
results never count as a successful adapter test.

**GB9 — mobile matrix.** `tests/mobile_native` is one Carrot app with an
Android and an iOS host. The Radish mobile workflow runs it on an x86-64
Android emulator and an Apple Silicon iOS Simulator:

- the built provider is installed, linked or packaged, and opened;
- a triangle is on screen, read back from a screenshot, not only submitted;
- the drawable changes size, and frames continue at the new size;
- the app goes to the background and back, and draws again;
- the device is recreated with everything made from it.

Both device triples are also linked with the same host and provider. A
Windows host (`tests/mobile_native/desktop.c`) runs the same app on a desktop.

These need a physical device and a person, and no automated run claims them:

- rendering with a phone's own Vulkan, GLES or Metal driver, on `aarch64`;
- presentation with display cutouts, high refresh rates and wide color;
- behavior under thermal limits and memory pressure, and loss of the real GPU;
- an iOS device build's signing and provisioning.
