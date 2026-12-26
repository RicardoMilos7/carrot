//! Core dumps of the programs `carrot test` starts (`spec/test-runner.md`, "Core dumps"): a test that panics on
//! purpose ends with `SIGABRT`, and the system would keep a dump of every one.

/// Turns core dumps off for every process started until the returned guard is dropped, unless `CARROT_CORE_DUMPS` is
/// set to something other than `0`. The limit is this process's own, which its children inherit: setting it in each
/// child would need a `fork` of the whole compiler for every test.
pub(crate) fn off() -> Guard {
    let keep = std::env::var_os("CARROT_CORE_DUMPS").is_some_and(|value| !value.is_empty() && value != "0");
    Guard(if keep { None } else { system::lower() })
}

/// Restores the limit when dropped.
pub(crate) struct Guard(#[allow(dead_code)] Option<system::Limit>);

#[cfg(unix)]
mod system {
    /// The limit that means "no dump". On Linux it is one byte and not zero: when `core_pattern` is a pipe, as with
    /// `systemd-coredump`, the kernel ignores the limit and starts the handler, except for a limit of exactly 1. A
    /// dump written to a file is not written either, because one byte cannot hold it.
    const NO_DUMP: libc::rlim_t = if cfg!(target_os = "linux") { 1 } else { 0 };

    pub(super) struct Limit(libc::rlimit);

    /// Lowers the soft limit only, so a program can still raise it again. `None` when nothing had to change.
    pub(super) fn lower() -> Option<Limit> {
        let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        // SAFETY: `old` is a valid place for the limit.
        if unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut old) } != 0 {
            return None;
        }
        // Outside Linux `NO_DUMP` is zero, which no limit is below.
        #[allow(clippy::unnecessary_min_or_max)]
        let rlim_cur = NO_DUMP.min(old.rlim_max);
        let new = libc::rlimit { rlim_cur, rlim_max: old.rlim_max };
        (new.rlim_cur != old.rlim_cur && set(&new)).then_some(Limit(old))
    }

    fn set(limit: &libc::rlimit) -> bool {
        // SAFETY: `limit` is a valid limit; the call only reads it.
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, limit) == 0 }
    }

    impl Drop for Limit {
        fn drop(&mut self) {
            set(&self.0);
        }
    }
}

#[cfg(not(unix))]
mod system {
    pub(super) struct Limit;

    pub(super) fn lower() -> Option<Limit> {
        None
    }
}
