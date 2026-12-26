# Versioned in-process plugin ABI

Issue #1845 designed a versioned in-process plugin ABI for Carrot applications. This document specifies the binary
layout, version negotiation rules, append-only extension rules, and allocator/teardown ownership contract implemented
by the official `plugin` package (`packages/plugin/`).

## Scope and decision

Carrot standardizes a **sized, versioned, append-only C function table** (`: C` structs) for **trusted,
application-owned plugins** loaded via `std.dylib.Library` or registered in-process.

Explicit non-goals:

- **Not a sandbox or security boundary.** In-process plugins share the host's address space and trust domain.
- **Not a global plugin discovery system.** Applications choose which paths and entry-point symbols to load.
- **Not a stable Carrot-native ABI.** All cross-boundary structs use `: C` layout and C calling conventions (`c fn`).

## ABI layout

### `PluginHeader`

Every plugin vtable starts at offset 0 with `PluginHeader`:

```carrot
struct PluginHeader : C, Copy, Clone, Eq, Debug {
    struct_size: usize,
    abi_major: u16,
    abi_minor: u16,
    feature_flags: u32,
}
```

- `struct_size`: exact byte size of the concrete vtable struct exported by the plugin (`PluginVTableV1.size()`,
  `PluginVTableV1_1.size()`, ...).
- `abi_major`: breaking ABI generation (`1` for v1.x).
- `abi_minor`: backwards-compatible append-only revision within `abi_major` (`0` for v1.0, `1` for v1.1).
- `feature_flags`: bitmask of optional capabilities advertised by the plugin (`FLAG_DESCRIBE_CAPS = 1`,
  `FLAG_BATCH_SCORE = 2`).

### `PluginBuffer`

```carrot
struct PluginBuffer : C, Copy, Clone, Eq, Debug {
    ptr: CPtr<u8>,
    len: usize,
}
```

Represents a plugin-allocated byte buffer returned from a callback. The host copies any bytes it needs and returns
`PluginBuffer` to the plugin's `free_buffer` callback.

### Base table (`PluginVTableV1`) and append-only extension (`PluginVTableV1_1`)

```carrot
struct PluginVTableV1 : C, Copy {
    header: PluginHeader,
    name: c fn(): CPtr<CChar>,
    create: c fn(i64): CPtr<CVoid>,
    transform: c fn(CPtr<CVoid>, CPtr<u8>, usize, CPtr<PluginBuffer>): i32,
    free_buffer: c fn(PluginBuffer),
    destroy: c fn(CPtr<CVoid>),
}

struct PluginVTableV1_1 : C, Copy {
    v1: PluginVTableV1,
    describe_caps: c fn(CPtr<CVoid>, CPtr<PluginBuffer>): i32,
    batch_score: c fn(CPtr<CVoid>, CPtr<i64>, usize): i64,
}
```

### Append-only evolution rules

1. **Never reorder, resize, remove, or change the signature of an existing field** within the same `abi_major`.
2. **Embed the previous version's table as the first field** (`v1: PluginVTableV1`) so C layout preserves offsets.
3. **Bump `abi_minor`** whenever new fields are appended and set `header.struct_size` to the new struct's full size.
4. **Guard every extended field read** by checking **both** `header.abi_minor >= target_minor` and
   `header.struct_size >= TargetVTable.size()`, plus a null check on the optional callback pointer.
5. **Bump `abi_major`** for any breaking signature or layout change.

## Version negotiation (`negotiate_abi`)

When loading a plugin (either from `LoadedPlugin.open(path, symbol)` where `symbol` has signature
`c fn(): CPtr<PluginHeader>`, or in-process via `LoadedPlugin.from_v1` / `LoadedPlugin.from_v1_1`), the host runs
these checks in order:

1. Reject null entry-point return (`PluginError.LoadFailed`).
2. Read `PluginHeader` and reject `header.struct_size < PluginHeader.size()` (`PluginError.TruncatedTable`).
3. Reject `header.abi_major != host_major` (`PluginError.IncompatibleMajor`).
4. Reject `header.abi_minor < min_minor` (`PluginError.TooOldMinor`).
5. Reject `header.struct_size < PluginVTableV1.size()` (`PluginError.TruncatedTable`).
6. Validate all five required v1.0 callbacks (`name`, `create`, `transform`, `free_buffer`, `destroy`) are non-null
   (`PluginError.NullRequiredCallback`).
7. If `header.abi_minor >= 1 && header.struct_size >= PluginVTableV1_1.size()`, read optional v1.1 callbacks
   (`describe_caps`, `batch_score`) when non-null; otherwise leave them absent so callers degrade cleanly.

## Allocator and teardown ownership

- **Never mix allocators across the ABI boundary.**
  - Handles allocated by `create` MUST be destroyed exclusively by the same plugin's `destroy` callback.
  - Buffers allocated by `transform` or `describe_caps` MUST be freed exclusively by the same plugin's `free_buffer`
    callback.
  - Inputs (`CPtr<u8>`, `CPtr<i64>`) borrowed from the host remain owned by the host and are valid only for the
    duration of the call.
- **No unload while plugin values are live.**
  - `LoadedPlugin` owns a `Shared<PluginInner>` holding the `std.dylib.Library` handle and an atomic `active_handles`
    counter.
  - Every `OpaqueHandle` retains a clone of `Shared<PluginInner>`.
  - `LoadedPlugin.try_unload(&mut self)` checks `active_handles == 0` (and no other `Shared` references) and returns
    `PluginError.StillInUse` without unloading if any handle is still live.
  - Dropping `LoadedPlugin` before an `OpaqueHandle` does **not** unload the library; the handle's `Drop` invokes
    `destroy` first while the library is still mapped, decrements `active_handles`, and only when the last
    `Shared<PluginInner>` drops does the backing `Library` close.

## Verification

`carrot test packages/plugin` verifies:

- Two compatible plugin versions (v1.0 base table and v1.1 append-only extended table) including clean degradation of
  v1.1 operations on a v1.0 plugin.
- Rejected mismatches: v2.0 incompatible major version, v1.0 rejected when `min_minor == 1`, truncated `struct_size`,
  and null required callbacks.
- Exact allocator/teardown pairing (`create`/`destroy`, `alloc`/`free_buffer`) with zero leaks under Carrot's checking
  allocator.
- Unload protection via both `try_unload()` returning `StillInUse` and early `LoadedPlugin` drop while an
  `OpaqueHandle` remains alive.
