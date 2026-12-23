# appdirs

Shared per-user application directories and atomic settings helpers (issue #1804; `spec/appdirs.md`).

Version `0.1.0`. Use it with `use appdirs`; it is an official package, so `carrot.toml` needs no entry for it. The
package's own guide is [`packages/appdirs/README.md`](../../packages/appdirs/README.md). Radish re-exports the same
API and delegates to this package, and `appdirs` imports only `std` and `tempfile`, so CLIs and services incur no UI
dependency.

## Requirements

Nothing beyond the compiler. The package uses the official `tempfile` package internally and has no native library
requirements.

## Worked example

Resolves a platform path from explicit fixtures, creates a directory explicitly, and saves and loads bounded UTF-8
settings atomically.

```carrot
use appdirs.{StorageKind, load_settings_text, resolve_storage, save_atomic}
use std.target.Os
use tempfile.TempDir

fn main() {
    let path = resolve_storage(Os.Linux, StorageKind.Cache, "org.example.notes", "/xdg", "/home/ada").unwrap()
    assert_eq(path.as_str(), "/xdg/org.example.notes")

    let dir = TempDir.new().unwrap()
    let target = dir.join("settings.toml")
    save_atomic(target.as_str(), "show_hints = true\n".as_bytes()).unwrap()
    assert_eq(load_settings_text(target.as_str()).unwrap().unwrap().as_str(), "show_hints = true\n")
}
```

Save it as `main.ct` and run it with `carrot run main.ct`, or copy the body into a package that declares `use
appdirs`. Every example in the package's doc comments is also compiled and run by `carrot test --doc`.

## Surface

Every public item and public method, in source order. Names are shown as `carrot doc` shows them: an item is
`module.Name`, and a package whose root re-exports it also reaches it from the root. Each row's summary is the first
sentence of the item's doc comment; the full text and the examples are on the generated site.

| Item | Signature | Summary |
| --- | --- | --- |
| `appdirs.PreferencesError` | `error enum PreferencesError : Copy, Clone, Eq, Debug` | Why a per-user app storage path could not be resolved. |
| `appdirs.StorageKind` | `enum StorageKind : Copy, Clone, Eq, Debug` | Which kind of app-owned data determines the root and retention policy. |
| `appdirs.StorageError` | `error enum StorageError : Clone, Eq, Debug` | Errors from explicitly creating a storage directory or reading a settings file. |
| `appdirs.valid_identifier` | `fn valid_identifier(id: str): bool` | Check whether an application ID is suitable for the portable storage layout. |
| `appdirs.windows_root` | `fn windows_root(value: str): Option<Path>` | Validate an absolute Windows drive or UNC root independently of the current OS. |
| `appdirs.resolve_storage` | `fn resolve_storage(system: Os, kind: StorageKind, id: str, configured: str, home: str): Result<Path, PreferencesError>` | Apply the selected platform's layout without reading the environment or filesystem. |
| `appdirs.storage_dir` | `fn storage_dir(app_id: str, kind: StorageKind = StorageKind.Config): Result<Path, PreferencesError>` | Resolve an absolute per-user app directory without creating anything. |
| `appdirs.preferences_dir` | `fn preferences_dir(app_id: str): Result<Path, PreferencesError>` | Resolve the same config directory as `storage_dir(app_id, StorageKind.Config)`. |
| `appdirs.create_storage_dir` | `fn create_storage_dir(app_id: str, kind: StorageKind = StorageKind.Config): Result<Path, StorageError>` | Explicitly create the chosen app directory and any missing parents. |
| `appdirs.save_atomic` | `fn save_atomic(path: str, bytes: [u8]): Result<(), IoError>` | Save the whole value with a synced same-directory replacement. |
| `appdirs.load_settings_text` | `fn load_settings_text(path: str, max_bytes: usize = 65536): Result<Option<String>, StorageError>` | Read at most `max_bytes` of UTF-8 settings, plus one byte to detect oversize. |
