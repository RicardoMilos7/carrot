# Provider ABI

`wgpu.h` (gfx-rs, MIT OR Apache-2.0) and `webgpu.h` (WebGPU native,
BSD-3-Clause) are unmodified from the [wgpu-native v29.0.1.1 release](https://github.com/gfx-rs/wgpu-native/releases/tag/v29.0.1.1),
`wgpu-linux-x86_64-release.zip`, `include/webgpu/`. See adjacent license
files. The optional runtime installer pins the archive SHA256 per platform.
Nothing is downloaded when Carrot builds a program.

`packages/gpu` automatically discovers the bundled `wgpu-native v29.0.1.1`
shipped with Carrot releases: it looks beside the executable, in `lib/`, in
`providers/`, in `CARROT_HOME/lib/`, in `~/.local/state/carrot/lib/`, and in
installed toolchains. `CARROT_WGPU_LIBRARY` remains available as an explicit
override that points at a specific library file. The library is loaded with
platform loader calls from the pure Carrot bridge in `src/ffi.ct`.

The headers remain the upstream bindgen inputs. Regenerate the checked-in
modules from a Linux x86-64 checkout with:

    python3 packages/gpu/tools/bindgen.py --carrot target/ci/carrot

This writes the typed declaration module `src/wgpu_bindings.ct` (from `wgpu.h`
and `webgpu.h`) and the private runtime dispatch table `src/wgpu_procs.ct`.
Pass `--check` to verify both checked-in modules, or `--raw /tmp/wgpu.ct` to
inspect the full bindgen output. The loader resolves every dispatch entry with
`GetProcAddress`/`dlsym`, checks the required version, and reports missing
entry points before creating an instance. No C source remains in the package.
