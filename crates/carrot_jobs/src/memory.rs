//! How much memory is free, and how much work that allows (`spec/build-tool.md`, BT16).

/// The memory of the machine, or of the control group this process is limited to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub total: u64,
    pub available: u64,
}

const GIB: u64 = 1 << 30;

impl State {
    /// What stays free for everything else: an eighth of the memory, at most 4 GiB.
    fn reserve(self) -> u64 {
        (self.total / 8).min(4 * GIB)
    }
}

/// Whether another heavy worker may start beside `running` others. Memory that cannot be read limits nothing.
pub fn may_start(running: usize, state: Option<State>) -> bool {
    running == 0 || state.is_none_or(|state| state.available >= state.reserve())
}

/// How many of `wanted` workers to start when each may need `each` bytes: as many as fit beside the reserve, and at
/// least one. Workers that start together all see the memory none of them has used yet, so they are counted first.
pub fn workers(wanted: usize, each: u64, state: Option<State>) -> usize {
    let Some(state) = state else { return wanted };
    let fit = state.available.saturating_sub(state.reserve()) / each.max(1);
    wanted.min(usize::try_from(fit).unwrap_or(usize::MAX).max(1))
}

/// [`workers`] for the memory that is free now. When not every worker fits, memory this process freed but its allocator
/// kept goes back to the system first: a front end that checked on many threads can leave hundreds of megabytes.
pub fn workers_now(wanted: usize, each: u64) -> usize {
    let fitting = workers(wanted, each, state());
    if fitting == wanted {
        return wanted;
    }
    release_unused();
    workers(wanted, each, state())
}

/// Gives the allocator's free memory back to the system.
pub(crate) fn release_unused() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: the call takes no pointer, and glibc lets any thread make it.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The memory now, or `None` where it cannot be read.
pub fn state() -> Option<State> {
    system::state()
}

#[cfg(target_os = "linux")]
mod system {
    use super::State;
    use std::path::Path;

    pub(super) fn state() -> Option<State> {
        let mut state = meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)?;
        // Only version 2 has the one hierarchy (`0::<path>`); every group above this process can have a limit.
        let groups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
        if let Some(path) = groups.lines().find_map(|line| line.strip_prefix("0::/")) {
            let root = Path::new("/sys/fs/cgroup");
            for group in root.join(path).ancestors().take_while(|group| group.starts_with(root)) {
                let read = |name: &str| std::fs::read_to_string(group.join(name)).ok();
                if let (Some(max), Some(current)) = (read("memory.max"), read("memory.current"))
                    && let Some(limit) = group_state(&max, &current, &read("memory.stat").unwrap_or_default())
                {
                    state.total = state.total.min(limit.total);
                    state.available = state.available.min(limit.available);
                }
            }
        }
        Some(state)
    }

    /// `MemTotal` and `MemAvailable`, which `/proc/meminfo` gives in KiB.
    pub(super) fn meminfo(text: &str) -> Option<State> {
        let field = |name: &str| {
            let rest = text.lines().find_map(|line| line.strip_prefix(name))?;
            Some(rest.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
        };
        Some(State { total: field("MemTotal:")?, available: field("MemAvailable:")? })
    }

    /// A control group's limit and what is left of it. File pages nobody used lately are given back when needed, so
    /// they count as free. `None` for a group without a limit (`max`).
    pub(super) fn group_state(max: &str, current: &str, stat: &str) -> Option<State> {
        let total = max.trim().parse::<u64>().ok()?;
        let current = current.trim().parse::<u64>().ok()?;
        let cache = stat.lines().find_map(|line| line.strip_prefix("inactive_file ")?.trim().parse().ok());
        Some(State { total, available: total.saturating_sub(current.saturating_sub(cache.unwrap_or(0))) })
    }
}

#[cfg(target_os = "macos")]
mod system {
    use super::State;

    /// `hw.memsize`, and the percentage of it the kernel counts as free (`kern.memorystatus_level`).
    pub(super) fn state() -> Option<State> {
        let total = read::<u64>(c"hw.memsize")?;
        let percent = read::<u32>(c"kern.memorystatus_level")?;
        Some(State { total, available: total / 100 * u64::from(percent.min(100)) })
    }

    fn read<T: Copy + Default>(name: &std::ffi::CStr) -> Option<T> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>();
        // SAFETY: `value` has room for `size` bytes, and `T` is an integer, which any bytes make.
        let status =
            unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut size, std::ptr::null_mut(), 0) };
        (status == 0 && size == std::mem::size_of::<T>()).then_some(value)
    }
}

#[cfg(windows)]
mod system {
    use super::State;

    /// `MEMORYSTATUSEX`.
    #[repr(C)]
    #[derive(Default)]
    struct Status {
        length: u32,
        load: u32,
        total_physical: u64,
        available_physical: u64,
        total_page_file: u64,
        available_page_file: u64,
        total_virtual: u64,
        available_virtual: u64,
        available_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
    }

    pub(super) fn state() -> Option<State> {
        let mut status = Status { length: std::mem::size_of::<Status>() as u32, ..Status::default() };
        // SAFETY: `status` is the structure the function fills, with its length set.
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
        ok.then_some(State { total: status.total_physical, available: status.available_physical })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod system {
    pub(super) fn state() -> Option<super::State> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gib(total: u64, available: u64) -> Option<State> {
        Some(State { total: total * GIB, available: available * GIB })
    }

    #[test]
    fn low_memory_starts_nothing_beside_the_one_that_always_runs() {
        assert!(may_start(3, gib(32, 20)));
        assert!(may_start(3, gib(32, 4)), "the reserve of 32 GiB is 4");
        assert!(!may_start(1, gib(32, 3)));
        assert!(may_start(0, gib(32, 0)), "one always runs");
        assert!(!may_start(1, Some(State { total: 4 * GIB, available: GIB / 4 })));
        assert!(may_start(1, gib(4, 1)), "the reserve is an eighth");
        assert!(may_start(9, None), "unknown memory limits nothing");
    }

    #[test]
    fn low_memory_lowers_the_workers_and_never_below_one() {
        assert_eq!(workers(16, GIB, gib(32, 28)), 16);
        assert_eq!(workers(16, GIB, gib(32, 10)), 6);
        assert_eq!(workers(16, GIB, gib(32, 4)), 1);
        assert_eq!(workers(16, GIB, gib(32, 0)), 1);
        assert_eq!(workers(1, GIB, gib(32, 28)), 1);
        assert_eq!(workers(16, GIB, None), 16);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_kernels_numbers_are_read() {
        let text = "MemTotal:       32000000 kB\nMemFree:  1 kB\nMemAvailable:   20000000 kB\n";
        assert_eq!(system::meminfo(text), Some(State { total: 32_768_000_000, available: 20_480_000_000 }));
        assert_eq!(system::meminfo("MemTotal: 1 kB\n"), None);
        let group = |max| system::group_state(max, "700\n", "anon 5\ninactive_file 200\n");
        assert_eq!(group("1000\n"), Some(State { total: 1000, available: 500 }));
        assert_eq!(group("600\n"), Some(State { total: 600, available: 100 }));
        assert_eq!(group("max\n"), None);
        assert!(state().is_some_and(|state| state.total > 0 && state.available <= state.total));
    }
}
