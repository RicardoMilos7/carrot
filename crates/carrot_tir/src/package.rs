//! The version of the package a program is built from (`[package] version` of the entry package's manifest), as
//! `build.package_version` reports it (`spec/const-eval.md`, CE4a). The query database records it here before it analyzes a
//! program, like the profile (`crate::profile`). It is empty for a program without a manifest or a version.
//!
//! `carrot check --workspace` analyzes several members at once, so the thread that analyzes a program has its version. A
//! thread that analyzed nothing (a code generation worker) reads the one recorded last.

use std::cell::RefCell;
use std::sync::{PoisonError, RwLock};

static VERSION: RwLock<String> = RwLock::new(String::new());

thread_local! {
    static OWN_VERSION: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Records the version of the entry package of the program this thread analyzes.
pub fn set_version(version: &str) {
    OWN_VERSION.with(|own| *own.borrow_mut() = Some(version.to_string()));
    let mut guard = VERSION.write().unwrap_or_else(PoisonError::into_inner);
    if *guard != version {
        *guard = version.to_string();
    }
}

/// The version of the entry package, or an empty string.
pub fn version() -> String {
    if let Some(own) = OWN_VERSION.with(|own| own.borrow().clone()) {
        return own;
    }
    VERSION.read().unwrap_or_else(PoisonError::into_inner).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_analyzed_at_once_keep_their_own_versions() {
        let both_set = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for mine in ["1.0.0", "2.0.0"] {
                let both_set = &both_set;
                scope.spawn(move || {
                    set_version(mine);
                    both_set.wait();
                    assert_eq!(version(), mine);
                });
            }
        });
        // A thread that analyzed nothing reads the one recorded last.
        assert!(["1.0.0", "2.0.0"].contains(&std::thread::spawn(version).join().unwrap().as_str()));
    }
}
