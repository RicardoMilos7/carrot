# appdirs

Shared per-user directories and atomic settings for Carrot CLIs, services, and desktop apps.
This package has no UI dependency and follows the same storage layout as Radish’s preferences API.

```carrot
use appdirs.{StorageKind, create_storage_dir, load_settings_text, save_atomic, storage_dir}

fn main() {
    let cache = storage_dir("org.example.notes", StorageKind.Cache).unwrap() // Only resolves a path.
    let config = create_storage_dir("org.example.notes").unwrap()           // Explicitly creates it.
    let path = config.join("notes.toml")
    if load_settings_text(path.as_str()).unwrap().is_none() {
        save_atomic(path.as_str(), "show_hints = true\n".as_bytes()).unwrap()
    }
    println(cache.as_str())
}
```

Linux selects the absolute XDG config/data/cache root or the corresponding HOME fallback.
macOS uses Library/Application Support and Library/Caches. Windows uses roaming AppData
for configuration and local AppData for data and cache. No missing or invalid root falls
back to the current working directory.

On Android and iOS, automatic path resolution returns `PreferencesError.UnsupportedPlatform`.
Use an app-private directory supplied by the platform host for explicit reads and saves; neither
`HOME` nor the current working directory identifies the app's storage container.

Use `resolve_storage` for pure tests with explicit OS and root inputs. Use only paths your app
owns when reading and writing settings. `save_atomic` syncs a same-directory temporary file
and replaces the destination, but does not guarantee directory-entry durability on power
failure or serialization with other writers. The example's read followed by a save is not
an exclusive-create operation.

The package imports only `std` and the official `tempfile` package, so stand-alone CLIs and services
using `appdirs` do not depend on Radish or a UI package. Radish re-exports these names and delegates to
this package, preserving its existing API and path results. The full rules and test list are in
[`spec/appdirs.md`](https://github.com/RicardoMilos7/carrot/blob/main/spec/appdirs.md).
