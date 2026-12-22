//! The build profile programs are compiled with (`spec/profiles.md`), as `build.profile` and `build.profile_name`
//! report it (`spec/const-eval.md`, CE4a). The driver records the profile's name here once it has resolved it, before
//! the front end starts, like the target (`crate::target`); a tool that never resolves one (the language server, the
//! REPL) sees `dev`, the default profile.

use std::sync::{OnceLock, RwLock};

fn slot() -> &'static RwLock<Option<String>> {
    static NAME: OnceLock<RwLock<Option<String>>> = OnceLock::new();
    NAME.get_or_init(|| RwLock::new(None))
}

/// Records the name of the profile the program is compiled with.
pub fn set(name: &str) {
    let mut guard = slot().write().unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.as_deref() == Some(name) {
        return;
    }
    *guard = Some(name.to_string());
}

/// The name of the profile programs are compiled with now: `dev` until the driver records another.
pub fn name() -> String {
    slot().read().unwrap_or_else(std::sync::PoisonError::into_inner).clone().unwrap_or_else(|| "dev".to_string())
}
