//! Running a build below the priority of everything else (`spec/build-tool.md`, BT17).

/// Lowers the priority of this thread and of every thread and process it starts from here on. `level` is Unix's
/// *nice* value, 1 to 19; Windows has the one class "below normal" for all of them. An error changes nothing.
pub fn lower_priority(level: u8) {
    if level > 0 {
        lower(level);
    }
}

#[cfg(unix)]
fn lower(level: u8) {
    // SAFETY: `setpriority` takes plain values; 0 is the caller.
    unsafe { libc::setpriority(libc::PRIO_PROCESS as _, 0, i32::from(level.min(19))) };
}

#[cfg(windows)]
fn lower(_level: u8) {
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn SetPriorityClass(process: *mut std::ffi::c_void, class: u32) -> i32;
    }
    // SAFETY: the current process's pseudo-handle is always valid.
    unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) };
}

#[cfg(not(any(unix, windows)))]
fn lower(_level: u8) {}
