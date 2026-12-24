//! The version of the package a program is built from (`[package] version` of the entry package's manifest), as
//! `build.package_version` reports it (`spec/const-eval.md`, CE4a). The query database records it here before it analyzes a
//! program, like the profile (`crate::profile`). It is empty for a program without a manifest or a version.

use std::sync::{PoisonError, RwLock};

static VERSION: RwLock<String> = RwLock::new(String::new());

/// Records the version of the entry package.
pub fn set_version(version: &str) {
    let mut guard = VERSION.write().unwrap_or_else(PoisonError::into_inner);
    if *guard != version {
        *guard = version.to_string();
    }
}

/// The version of the entry package, or an empty string.
pub fn version() -> String {
    VERSION.read().unwrap_or_else(PoisonError::into_inner).clone()
}
