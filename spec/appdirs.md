# The `appdirs` package: shared application directories and atomic settings

This file is the behavior of the `appdirs` official package (issue #1804). It provides the platform-specific
config/data/cache path rules and failure-safe settings helpers that Radish previously owned, as a standalone
package with no UI dependency. It is in `packages/appdirs`, reached with `use appdirs` and no manifest entry
(`packages.md`, PKG15). Radish re-exports the same API through its root and its `app_preferences` module delegates
to this package, so existing Radish path results and error values are unchanged.

## Decision

The shared surface is a small official package, not an additive `std` module. A CLI, service, or library can use
`use appdirs` without depending on Radish or any window/rendering package; `appdirs` imports only `std` and the
official `tempfile` package. The first cut includes both path resolution and atomic settings I/O because Radish
already needs both and callers should not reimplement either half. Resolving a path remains separate from
explicitly creating a directory or writing a file.

## Surface

```
error enum PreferencesError : Copy, Clone, Eq, Debug {
    InvalidIdentifier
    MissingRoot
    UnsupportedPlatform
}

enum StorageKind : Copy, Clone, Eq, Debug {
    Config
    Data
    Cache
}

error enum StorageError : Clone, Eq, Debug {
    Resolve { reason: PreferencesError }
    File { reason: IoError }
    TooLarge { limit: usize }
    InvalidText
}

fn valid_identifier(id: str): bool
fn windows_root(value: str): Option<Path>
fn resolve_storage(system: Os, kind: StorageKind, id: str, configured: str, home: str):
    Result<Path, PreferencesError>
fn storage_dir(app_id: str, kind: StorageKind = StorageKind.Config): Result<Path, PreferencesError>
fn preferences_dir(app_id: str): Result<Path, PreferencesError>
fn create_storage_dir(app_id: str, kind: StorageKind = StorageKind.Config): Result<Path, StorageError>
fn save_atomic(path: str, bytes: [u8]): Result<(), IoError>
fn load_settings_text(path: str, max_bytes: usize = 65536): Result<Option<String>, StorageError>
```

`StorageError.Resolve` wraps a resolution failure; `StorageError.File` wraps I/O; `create_storage_dir` and
`load_settings_text` share those wrappers.

## Rules

- **APP1. Application identifiers.** An ID is at most 128 bytes and has at least two `.`-separated labels. Each
  label is non-empty, begins and ends with a lower-case ASCII letter or digit, and contains only lower-case ASCII
  letters, digits, and internal `-`. The first label may not be a Windows reserved name (`con`, `prn`, `aux`, `nul`,
  or `com`/`lpt` followed by one digit). Anything else, including `/`, `\`, `:`, `..`, uppercase, non-ASCII, NUL, or
  a single label, is `PreferencesError.InvalidIdentifier`. The identifier check runs before the platform check.
- **APP2. Pure platform layouts.** `resolve_storage(system, kind, id, configured, home)` computes a path from its
  explicit arguments and never reads the environment or filesystem. `configured` is the storage-kind-specific
  environment value and `home` is `HOME`.
  - Linux: an absolute `configured` root (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, or `XDG_CACHE_HOME`) is used directly;
    a relative root counts as unset. Otherwise the absolute `home` supplies `.config`, `.local/share`, or `.cache`.
    The application directory is `<root>/<id>`.
  - macOS: an absolute `home` supplies `Library/Application Support/<id>` for config and data, with `/Data` appended
    for data, and `Library/Caches/<id>` for cache. `configured` is ignored.
  - Windows: `configured` must be an absolute drive root or an ordinary UNC share (`\\server\share...`). Device
    namespaces (`\\?\...`, `//./...`), relative or drive-relative roots, incomplete UNC paths, dot server/share
    components, and NUL bytes are rejected. Config resolves to `<root>\<id>`, data to `<root>\<id>\Data`, and cache
    to `<root>\<id>\Cache`.
  - A missing or invalid root is `PreferencesError.MissingRoot`; resolution never falls back to the working directory.
  - Android and iOS return `PreferencesError.UnsupportedPlatform` for a valid ID; paths must come from the platform
    host. WASI and browser return `MissingRoot`.
- **APP3. Path resolution is read-only.** `storage_dir` reads the process environment (`XDG_*` on Linux, `HOME` on
  Linux/macOS, `APPDATA` for Windows config, `LOCALAPPDATA` for Windows data/cache) and calls `resolve_storage`.
  `preferences_dir(id)` is shorthand for `storage_dir(id, StorageKind.Config)`. Neither creates a directory, checks
  whether it exists, or inspects files.
- **APP4. Explicit creation.** `create_storage_dir` resolves the path, then calls `fs.create_dir_all`. An existing
  directory is success; an existing file is never removed or replaced, and the error is `StorageError.File`. A
  resolution error is `StorageError.Resolve`.
- **APP5. Atomic settings replacement.** `save_atomic` requires the parent directory to exist and rejects a NUL path,
  a directory-shaped path whose final component is not the requested file name, and on Windows invalid file names
  (colon, trailing dot or space), absolute paths whose parent is not a valid `windows_root`, and relative paths with
  a drive prefix or rooted slash. It canonicalizes the parent once before staging, creates a same-directory temporary
  file with `tempfile.TempFile.new_in`, writes the bytes, syncs and closes it, and replaces the destination through
  one `persist_closed` rename. On failure the previous destination is unchanged. Success means the replacement was
  made; it does not promise that a new directory entry survives power loss, serialization with other writers, or
  concurrent readers' permissions. The parent is not created; callers create it separately.
- **APP6. Bounded settings text.** `load_settings_text(path, max_bytes = 65536)` opens the file, reads at most
  `max_bytes + 1` bytes, and returns `Option.None` for `NotFound`, `StorageError.TooLarge` when over the limit,
  `StorageError.InvalidText` for non-UTF-8 data, `StorageError.File` for other I/O failures, and a NUL path is
  `StorageError.File { reason: IoError.InvalidInput }`. It never writes or overwrites the file.
- **APP7. Radish compatibility and standalone use.** Radish's root `PreferencesError`, `StorageError`, `StorageKind`,
  `storage_dir`, `preferences_dir`, `create_storage_dir`, `save_atomic`, and `load_settings_text` keep their names,
  signatures, error values, and path results by re-exporting/delegating to `appdirs`. `appdirs` has no dependency on
  Radish, `window`, `graphics`, or other UI packages; a package that only uses `appdirs` pins only `appdirs` and
  `tempfile` (with `tempfile`'s own official dependencies) in its lockfile.

## Tests

| Rule | Tests |
| --- | --- |
| APP1, APP2 | `packages/appdirs/src/appdirs.ct`: `App path fixtures cover XDG, macOS Library, and Windows AppData for every kind`, `App settings use the host's absolute per-user config root without touching the filesystem`, `App storage separates durable data from cache using each platform's own absolute roots`, `Mobile storage never treats desktop roots as an app sandbox`, `App settings reject relative roots, invalid UNC roots and unsafe identifiers`; Radish delegation tests in `packages/radish/src/app_preferences.ct` |
| APP3, APP4 | `packages/appdirs/src/appdirs.ct`: `App settings discovery follows the process environment and never writes a directory`, `App storage resolution is read-only and explicit directory creation preserves existing files`; Radish tests in `packages/radish/src/app_preferences.ct` |
| APP5, APP6 | `packages/appdirs/src/appdirs.ct`: `App atomic settings keep the old bytes until a Unicode replacement commits`, `App settings text distinguishes missing, bounded complete and non-UTF8 input`; Radish tests in `packages/radish/src/app_preferences.ct` |
| APP7 | `tests/s3_radish/standalone_appdirs` (uses only `appdirs`/`tempfile`, committed lockfile has no Radish/UI packages), Radish root API tests and examples |

Run the package source tests with `carrot_test_driver check_source_tests appdirs radish` (or
`carrot test packages/appdirs` and `carrot test packages/radish`), the standalone fixture with
`target/carrot_test_driver -v s3_radish/standalone_appdirs`, and the package doc tests with
`carrot test --doc packages/appdirs`. CI runs these on Linux, macOS, and Windows; the pure fixtures run on every
host regardless of the host platform, while host filesystem/Unicode behavior is exercised on each CI OS.
