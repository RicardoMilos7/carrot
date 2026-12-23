//! The process tree owned by `carrot watch run` (issue #1820, spec/watch.md WT6).
//!
//! On Unix the launched program starts in a process group of its own, and on Windows it is assigned to a job object.
//! Both contain the program and the helpers it starts, so a restart or Ctrl-C stops the whole tree and never sends a
//! signal to an unrelated process. A bounded graceful request is followed by a forced stop; a tree is released when
//! its [`ProcessTree`] is dropped.

use std::io;
use std::process::ExitStatus;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How long the tree gets to exit after a graceful stop request before it is killed outright.
const GRACE: Duration = Duration::from_secs(2);
/// How long a forced stop waits for the tree's processes to disappear.
const FORCE_WAIT: Duration = Duration::from_secs(5);
/// How often the tree is checked while it is shutting down.
const CHECK_EVERY: Duration = Duration::from_millis(20);

#[cfg(not(any(unix, windows)))]
pub(super) use fallback::ProcessTree;
#[cfg(unix)]
pub(super) use unix::ProcessTree;
#[cfg(windows)]
pub(super) use windows::ProcessTree;

/// Installs the interrupt handler that sets the watcher's stop flag. Ctrl-C then leaves the watch loop through its
/// normal exit, where the running [`ProcessTree`] is dropped and cleaned up.
pub(super) fn install_interrupt_handler() -> io::Result<()> {
    #[cfg(unix)]
    {
        let handler = on_interrupt as *const () as libc::sighandler_t;
        for signal in [libc::SIGINT, libc::SIGTERM] {
            let previous = unsafe { libc::signal(signal, handler) };
            if previous == libc::SIG_ERR {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        windows::install_ctrl_handler(on_console_ctrl)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(())
    }
}

#[cfg(unix)]
extern "C" fn on_interrupt(_signal: libc::c_int) {
    super::STOP.store(true, Ordering::SeqCst);
}

#[cfg(windows)]
extern "system" fn on_console_ctrl(kind: u32) -> i32 {
    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;
    const CTRL_CLOSE_EVENT: u32 = 2;
    const CTRL_LOGOFF_EVENT: u32 = 5;
    const CTRL_SHUTDOWN_EVENT: u32 = 6;
    if matches!(kind, CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT) {
        super::STOP.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}

/// The running program in its own process group (Unix), job object (Windows), or direct child (elsewhere).
#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};
    use std::time::Instant;

    pub(in crate::watch) struct ProcessTree {
        child: Child,
        pgid: libc::pid_t,
        status: Option<ExitStatus>,
        cleaned: bool,
    }

    impl ProcessTree {
        pub(in crate::watch) fn spawn(command: &mut Command) -> io::Result<ProcessTree> {
            // The child becomes the leader of its own process group, so every helper it starts without detaching
            // shares the group and can be stopped without touching anything outside it.
            command.process_group(0);
            let child = command.spawn()?;
            let pgid = child.id() as libc::pid_t;
            Ok(ProcessTree { child, pgid, status: None, cleaned: false })
        }

        pub(in crate::watch) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.status {
                return Ok(Some(status));
            }
            let status = self.child.try_wait()?;
            if let Some(status) = status {
                self.status = Some(status);
                if !self.group_exists() {
                    self.cleaned = true;
                }
            }
            Ok(status)
        }

        pub(in crate::watch) fn terminate(&mut self) {
            if self.cleaned {
                return;
            }
            if !self.group_exists() {
                self.cleaned = true;
                return;
            }
            unsafe {
                libc::kill(-self.pgid, libc::SIGTERM);
            }
            if self.wait_for_group(GRACE) {
                self.cleaned = true;
                return;
            }
            unsafe {
                libc::kill(-self.pgid, libc::SIGKILL);
            }
            let _ = self.wait_for_group(FORCE_WAIT);
            self.cleaned = true;
        }

        /// Reaps the launched child as it exits and waits until no process remains in the group or `timeout` passes.
        fn wait_for_group(&mut self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            loop {
                self.reap();
                if !self.group_exists() {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(CHECK_EVERY);
            }
        }

        fn reap(&mut self) {
            if self.status.is_some() {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                self.status = Some(status);
            }
        }

        fn group_exists(&self) -> bool {
            let result = unsafe { libc::kill(-self.pgid, 0) };
            if result == 0 {
                return true;
            }
            // ESRCH means the group is empty. EPERM (not expected for our own group) still means it exists.
            !matches!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH))
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::Instant;

    #[test]
    fn dropping_the_tree_terminates_the_program_and_its_helpers() {
        let file = std::env::temp_dir().join(format!("carrot-process-tree-{}.pid", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let script = "sleep 30 & echo $! > \"$1\"; wait";
        let mut command = Command::new("sh");
        command.args(["-c", script, "sh"]).arg(&file);
        let tree = ProcessTree::spawn(&mut command).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let pid = loop {
            if let Ok(text) = std::fs::read_to_string(&file)
                && let Ok(pid) = text.trim().parse::<libc::pid_t>()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "the helper did not start");
            std::thread::sleep(CHECK_EVERY);
        };
        assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "the helper is not running before cleanup");
        drop(tree);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            if !alive {
                break;
            }
            assert!(Instant::now() < deadline, "the helper survived dropping its tree");
            std::thread::sleep(CHECK_EVERY);
        }
        let _ = std::fs::remove_file(&file);
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use core::ffi::c_void;
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr;
    use std::time::Instant;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;
    type Handler = extern "system" fn(u32) -> i32;

    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const CREATE_SUSPENDED: u32 = 0x00000004;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x00000200;
    const CTRL_BREAK_EVENT: u32 = 1;
    const TH32CS_SNAPTHREAD: u32 = 0x00000004;
    const THREAD_SUSPEND_RESUME: u32 = 0x0002;
    const JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION: i32 = 1;
    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x00002000;
    const WAIT_OBJECT_0: u32 = 0;

    #[repr(C)]
    struct BasicAccountingInformation {
        total_user_time: i64,
        total_kernel_time: i64,
        this_period_total_user_time: i64,
        this_period_total_kernel_time: i64,
        total_page_fault_count: Dword,
        total_processes: Dword,
        active_processes: Dword,
        total_terminated_processes: Dword,
    }

    #[repr(C)]
    struct ThreadEntry32 {
        size: Dword,
        usage_count: Dword,
        thread_id: Dword,
        owner_process_id: Dword,
        base_priority: i32,
        delta_priority: i32,
        flags: Dword,
    }

    #[repr(C)]
    struct BasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: Dword,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: Dword,
        affinity: usize,
        priority_class: Dword,
        scheduling_class: Dword,
    }

    #[repr(C)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    struct ExtendedLimitInformation {
        basic: BasicLimitInformation,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<Handler>, add: Bool) -> Bool;
        fn CreateJobObjectW(attributes: *const c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *const c_void, length: Dword) -> Bool;
        fn QueryInformationJobObject(
            job: Handle,
            class: i32,
            info: *mut c_void,
            length: Dword,
            return_length: *mut Dword,
        ) -> Bool;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> Bool;
        fn WaitForSingleObject(handle: Handle, milliseconds: Dword) -> Dword;
        fn CloseHandle(handle: Handle) -> Bool;
        fn CreateToolhelp32Snapshot(flags: Dword, process_id: Dword) -> Handle;
        fn Thread32First(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
        fn Thread32Next(snapshot: Handle, entry: *mut ThreadEntry32) -> Bool;
        fn OpenThread(access: Dword, inherit: Bool, thread_id: Dword) -> Handle;
        fn ResumeThread(thread: Handle) -> Dword;
        fn GenerateConsoleCtrlEvent(control: Dword, group: Dword) -> Bool;
    }

    pub(super) fn install_ctrl_handler(handler: Handler) -> io::Result<()> {
        let ok = unsafe { SetConsoleCtrlHandler(Some(handler), 1) };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    struct Job(Handle);

    impl Job {
        fn create() -> io::Result<Job> {
            let handle = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Job(handle);
            let mut info: ExtendedLimitInformation = unsafe { std::mem::zeroed() };
            info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = unsafe {
                SetInformationJobObject(
                    job.0,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    &info as *const ExtendedLimitInformation as *const c_void,
                    size_of::<ExtendedLimitInformation>() as Dword,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }

        fn assign(&self, process: Handle) -> io::Result<()> {
            let ok = unsafe { AssignProcessToJobObject(self.0, process) };
            if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }

        fn terminate(&self) {
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }

        /// Whether the job has no running processes. `JobObjectBasicAccountingInformation` counts the active
        /// processes directly; the job handle's signaled state alone is not reliable for an ordinary exit.
        fn empty(&self) -> bool {
            let mut info: BasicAccountingInformation = unsafe { std::mem::zeroed() };
            let ok = unsafe {
                QueryInformationJobObject(
                    self.0,
                    JOB_OBJECT_BASIC_ACCOUNTING_INFORMATION,
                    &mut info as *mut BasicAccountingInformation as *mut c_void,
                    size_of::<BasicAccountingInformation>() as Dword,
                    ptr::null_mut(),
                )
            };
            if ok != 0 {
                return info.active_processes == 0;
            }
            let state = unsafe { WaitForSingleObject(self.0, 0) };
            state == WAIT_OBJECT_0
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub(in crate::watch) struct ProcessTree {
        child: Child,
        job: Job,
        status: Option<ExitStatus>,
        cleaned: bool,
    }

    impl ProcessTree {
        pub(in crate::watch) fn spawn(command: &mut Command) -> io::Result<ProcessTree> {
            let job = Job::create()?;
            // Start suspended so the program belongs to the job before it can start any helper of its own. The new
            // process group keeps Ctrl-Break aimed at it from reaching the watcher.
            command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_SUSPENDED);
            let mut child = command.spawn()?;
            let process = child.as_raw_handle() as Handle;
            if let Err(error) = job.assign(process) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            if let Err(error) = resume_process(&child) {
                job.terminate();
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            Ok(ProcessTree { child, job, status: None, cleaned: false })
        }

        pub(in crate::watch) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.status {
                return Ok(Some(status));
            }
            let status = self.child.try_wait()?;
            if let Some(status) = status {
                self.status = Some(status);
                if self.job.empty() {
                    self.cleaned = true;
                }
            }
            Ok(status)
        }

        pub(in crate::watch) fn terminate(&mut self) {
            if self.cleaned {
                return;
            }
            if self.job.empty() {
                self.cleaned = true;
                return;
            }
            self.reap();
            // A Ctrl-Break is aimed at the process group created for the launched child. Only send it while that
            // child is still alive, so its process-group id cannot have been reused by an unrelated process.
            let group = self.child.id();
            let sent = self.status.is_none() && unsafe { GenerateConsoleCtrlEvent(CTRL_BREAK_EVENT, group) } != 0;
            if sent && self.wait_for_job(GRACE) {
                self.cleaned = true;
                return;
            }
            self.job.terminate();
            let _ = self.wait_for_job(FORCE_WAIT);
            self.cleaned = true;
        }

        fn wait_for_job(&mut self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            loop {
                self.reap();
                if self.job.empty() {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(CHECK_EVERY);
            }
        }

        fn reap(&mut self) {
            if self.status.is_some() {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                self.status = Some(status);
            }
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            self.terminate();
        }
    }

    /// Resumes the primary thread of a child created with `CREATE_SUSPENDED`.
    fn resume_process(child: &Child) -> io::Result<()> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut entry: ThreadEntry32 = unsafe { std::mem::zeroed() };
        entry.size = size_of::<ThreadEntry32>() as Dword;
        let mut resumed = false;
        let mut result = Ok(());
        let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
        while more {
            if entry.owner_process_id == child.id() {
                let thread = unsafe { OpenThread(THREAD_SUSPEND_RESUME, 0, entry.thread_id) };
                if thread.is_null() {
                    result = Err(io::Error::last_os_error());
                    break;
                }
                let previous = unsafe { ResumeThread(thread) };
                unsafe {
                    CloseHandle(thread);
                }
                if previous == u32::MAX {
                    result = Err(io::Error::last_os_error());
                    break;
                }
                resumed = true;
            }
            entry.size = size_of::<ThreadEntry32>() as Dword;
            more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
        }
        unsafe {
            CloseHandle(snapshot);
        }
        if result.is_ok() && !resumed {
            result = Err(io::Error::other("cannot resume the started program"));
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn terminating_the_job_stops_the_program_and_its_helpers() {
            let mut command = Command::new("cmd");
            command.args(["/C", "ping -n 60 127.0.0.1 >NUL"]);
            let mut tree = ProcessTree::spawn(&mut command).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            assert!(!tree.job.empty(), "the launched tree exited before it could be tested");
            tree.terminate();
            assert!(tree.job.empty(), "the job still has processes after cleanup");
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod fallback {
    use super::*;
    use std::process::{Child, Command};

    pub(in crate::watch) struct ProcessTree {
        child: Child,
        status: Option<ExitStatus>,
        cleaned: bool,
    }

    impl ProcessTree {
        pub(in crate::watch) fn spawn(command: &mut Command) -> io::Result<ProcessTree> {
            Ok(ProcessTree { child: command.spawn()?, status: None, cleaned: false })
        }

        pub(in crate::watch) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            if let Some(status) = self.status {
                return Ok(Some(status));
            }
            let status = self.child.try_wait()?;
            if let Some(status) = status {
                self.status = Some(status);
                self.cleaned = true;
            }
            Ok(status)
        }

        pub(in crate::watch) fn terminate(&mut self) {
            if self.cleaned {
                return;
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.cleaned = true;
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}
