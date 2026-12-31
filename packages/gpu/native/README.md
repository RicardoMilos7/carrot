# Provider ABI

`webgpu.h` (WebGPU native, BSD-3-Clause) and the base declarations in
`wgpu.h` (gfx-rs, MIT OR Apache-2.0) originate from the
[wgpu-native v29.0.1.1 release](https://github.com/gfx-rs/wgpu-native/releases/tag/v29.0.1.1),
`wgpu-linux-x86_64-release.zip`, `include/webgpu/`. See adjacent license
files. Existing declarations and their numeric values are unchanged.
`wgpu.h` appends Carrot provider extensions for runtime memory hints,
acceleration structures (BLAS/TLAS, build entries and acceleration-structure
bindings), BLAS compaction and readiness queries, TLAS instance flags and an
additive `wgpuTlasSetInstanceEx` with `intersection_index`, ray tracing
pipelines with shader binding tables and trace commands, texture view component
swizzles and binding view dimensions, runtime DXC selection fields on
`WGPUInstanceExtras`, a thread-local `wgpuInstanceGetLastError` for surface
creation failures, and BLAS/TLAS input buffer usage bits. They are additive so
existing callers and programs compile and run unchanged. The remaining v29 C
entry points have implementations or documented unsupported status: async
pipeline requests complete inline with future id 0, render bundles execute,
instance/proc/feature/WGSL queries read the real instance, labels are stored on
handles, external textures are reference counted, buffer map state tracks
Unmapped/Pending/Mapped, and the C logging hooks are no-ops on wgpu 31.

The runtime library is no longer the prebuilt upstream archive. The
`crates/carrot_gpu_provider` crate implements the same C ABI directly on the
Rust `wgpu` crate (31.0.1) and exports the historical `wgpu_native` library
basename (`wgpu_native.dll`, `libwgpu_native.so`, `libwgpu_native.dylib`, or
`libwgpu_native.a`). `wgpuGetVersion()` reports the compatible 29.0.1.1 ABI
value. The provider generates its Rust bindings from these headers.

Build and install it with the optional runtime installer, which runs
`cargo rustc --release -p carrot_gpu_provider` and copies the library (or
cross-builds any supported host/mobile `--target <triple>` output form):

    python3 packages/gpu/tools/provider.py target/wgpu

`tests/mobile_native/test_smoke.py` covers target triple resolution, crate type
and artifact names, failed/missing builds and refused overwrites.
`tests/check_provider.py --library <file>` smoke-loads a built host library and
creates and releases an instance; the WebGPU workflow runs it on Linux, macOS
and Windows. On macOS it also checks that the dylib's install name is
`@rpath/libwgpu_native.dylib`, which the crate's `build.rs` sets on Apple
targets so the library is relocatable.

No network download is performed by the installer and nothing is built when
Carrot compiles an ordinary program. Building the provider requires Cargo and
the workspace's Rust dependencies; running a program that supplies its own
provider library does not.

`packages/gpu` discovers the library by the existing names: it looks beside
the executable, in `lib/`, in `providers/`, in `CARROT_HOME/lib/`, in
`~/.local/state/carrot/lib/`, and in installed toolchains.
`CARROT_WGPU_LIBRARY` remains available as an explicit override that points
at a specific library file. The library is loaded with platform loader calls
from the pure Carrot bridge in `src/ffi.ct`. Missing-provider and
ABI-mismatch diagnostics name Carrot's provider (`carrot_gpu_provider`) and
point to `packages/gpu/tools/provider.py` or a matching `CARROT_WGPU_LIBRARY`;
the upstream v29.0.1.1 archive lacks required entry points such as
`wgpuInstanceGetLastError`.

The headers remain the bindgen inputs. Regenerate the checked-in modules from
a Linux x86-64 checkout with:

    python3 packages/gpu/tools/bindgen.py --carrot target/ci/carrot

This writes the typed declaration module `src/wgpu_bindings.ct` (from `wgpu.h`
and `webgpu.h`) and the private runtime dispatch table `src/wgpu_procs.ct`.
Pass `--check` to verify both checked-in modules, or `--raw /tmp/wgpu.ct` to
inspect the full bindgen output. The loader resolves every dispatch entry with
`GetProcAddress`/`dlsym`, checks the required version, and reports missing
entry points before creating an instance. No C source remains in the package.
