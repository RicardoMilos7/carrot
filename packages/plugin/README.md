# plugin

Versioned, sized, append-only in-process C ABI for trusted application-owned plugins.

This package standardizes a C-compatible vtable handshake (`PluginHeader`, `PluginVTableV1`, `PluginVTableV1_1`),
ABI negotiation (`negotiate_abi`), and reference-counted handle wrappers (`LoadedPlugin`, `OpaqueHandle`) built on
`std.dylib.Library` and `Shared`.

## Design guarantees

- **Sized and versioned header:** every plugin table begins with `PluginHeader { struct_size, abi_major, abi_minor, feature_flags }`.
- **Append-only minor extensions:** minor versions append fields after `PluginVTableV1` (`PluginVTableV1_1`). The host only reads extended fields when both `abi_minor >= 1` and `struct_size >= PluginVTableV1_1.size()`.
- **Major mismatches and truncated tables fail fast:** `negotiate_abi` returns typed `PluginError` variants (`IncompatibleMajor`, `TooOldMinor`, `TruncatedTable`, `NullRequiredCallback`).
- **Explicit allocator and teardown ownership:** the plugin allocates its own opaque handles and `PluginBuffer` outputs and exposes `destroy` and `free_buffer` callbacks. The host never frees plugin memory with the host allocator.
- **No unload while handles are live:** every `OpaqueHandle` retains a `Shared` reference to the loaded plugin. `LoadedPlugin.try_unload()` returns `PluginError.StillInUse` while any handle exists, and dropping `LoadedPlugin` early still keeps the underlying library loaded until the final `OpaqueHandle` has run `destroy` and dropped.

See `spec/plugin-abi.md` for the full ABI specification and non-goals.

Verification: `carrot test packages/plugin` runs the v1.0/v1.1 compatibility, v2.0/truncation rejection, teardown ownership, and unload-guard tests.
