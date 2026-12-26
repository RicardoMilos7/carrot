//! The pool itself. On Unix it is a FIFO that holds one byte per free slot, as in GNU make 4.4 (`fifo:PATH`); on
//! Windows it is a named semaphore. Both are found by name, so no handle has to be inherited, and a test program
//! that gets a clean environment cannot reach it.

#[cfg(not(any(unix, windows)))]
use none as system;
#[cfg(unix)]
use unix as system;
#[cfg(windows)]
use windows as system;

use std::sync::Mutex;

/// The most slots a pool is made with: far more than any machine has CPUs, and less than a FIFO holds.
const MAX_SLOTS: usize = 4096;

pub(crate) struct Pool {
    shared: system::Shared,
    /// The process's implicit slot.
    implicit: system::Implicit,
    /// For a pool this process made: how many slots it has.
    size: Option<Mutex<usize>>,
}

/// One slot in use. Dropping it gives it back.
pub(crate) struct Token<'a> {
    pool: &'a Pool,
    kind: Kind,
}

#[derive(Clone, Copy)]
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
enum Kind {
    Implicit,
    /// A token of the pool. Make asks for the same byte back.
    Shared(u8),
    /// The pool cannot be read any more: the worker runs, as without a pool.
    Free,
}

impl Pool {
    pub(crate) fn create(size: usize) -> Option<Pool> {
        let size = size.min(MAX_SLOTS);
        let pool =
            Pool { shared: system::Shared::create()?, implicit: system::Implicit::new()?, size: Some(Mutex::new(1)) };
        pool.raise_to(size);
        Some(pool)
    }

    /// The pool an outer process made, or `None` when it cannot be opened.
    pub(crate) fn join(auth: &str) -> Option<Pool> {
        Some(Pool { shared: system::Shared::open(auth)?, implicit: system::Implicit::new()?, size: None })
    }

    pub(crate) fn raise_to(&self, wanted: usize) {
        let Some(size) = &self.size else { return };
        let mut size = size.lock().unwrap_or_else(|e| e.into_inner());
        while *size < wanted.min(MAX_SLOTS) {
            self.shared.release(b'+');
            *size += 1;
        }
    }

    /// The flags that name this pool, when this process made it and it has a name flags can hold.
    pub(crate) fn flags(&self) -> Option<String> {
        let size = *self.size.as_ref()?.lock().unwrap_or_else(|e| e.into_inner());
        let auth = self.shared.auth()?;
        (!auth.contains(char::is_whitespace)).then(|| format!("-j{size} --jobserver-auth={auth}"))
    }

    pub(crate) fn remove_name(&self) {
        if self.size.is_some() {
            self.shared.remove_name();
        }
    }

    /// Waits for the implicit slot or a token of the pool, whichever is free first.
    pub(crate) fn acquire(&self) -> Token<'_> {
        Token { pool: self, kind: system::acquire(&self.implicit, &self.shared) }
    }
}

impl Drop for Token<'_> {
    fn drop(&mut self) {
        match self.kind {
            Kind::Implicit => self.pool.implicit.release(),
            Kind::Shared(byte) => self.pool.shared.release(byte),
            Kind::Free => {}
        }
    }
}

/// A name no other pool on the machine has.
#[cfg(any(unix, windows))]
fn unique_name() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static MADE: AtomicU32 = AtomicU32::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("carrot-jobs-{}-{}-{now:x}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed))
}

#[cfg(unix)]
mod unix {
    use super::Kind;
    use std::ffi::CString;
    use std::fs::{File, OpenOptions};
    use std::io::{ErrorKind, PipeReader, PipeWriter, Read, Write};
    use std::os::fd::{AsRawFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::{Path, PathBuf};

    /// The FIFO's two ends. Both are non-blocking file descriptions of this process's own, so waiting is `poll`'s.
    pub(super) struct Shared {
        read: File,
        write: File,
        path: Option<PathBuf>,
    }

    /// The implicit slot: a pipe of this process that holds a byte while the slot is free.
    pub(super) struct Implicit {
        read: PipeReader,
        write: PipeWriter,
    }

    impl Shared {
        pub(super) fn create() -> Option<Shared> {
            let path = std::env::temp_dir().join(super::unique_name());
            let name = CString::new(path.as_os_str().as_bytes()).ok()?;
            // SAFETY: `name` is a NUL-terminated string that outlives the call.
            if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
                return None;
            }
            let opened = open_fifo(&path);
            if opened.is_none() {
                let _ = std::fs::remove_file(&path);
            }
            let (read, write) = opened?;
            Some(Shared { read, write, path: Some(path) })
        }

        pub(super) fn open(auth: &str) -> Option<Shared> {
            let (read, write) = match auth.strip_prefix("fifo:") {
                Some(path) => open_fifo(Path::new(path))?,
                None => {
                    let (read, write) = auth.split_once(',')?;
                    (reopen(read.parse().ok()?, false)?, reopen(write.parse().ok()?, true)?)
                }
            };
            Some(Shared { read, write, path: None })
        }

        pub(super) fn auth(&self) -> Option<String> {
            Some(format!("fifo:{}", self.path.as_ref()?.to_str()?))
        }

        pub(super) fn remove_name(&self) {
            if let Some(path) = &self.path {
                let _ = std::fs::remove_file(path);
            }
        }

        pub(super) fn release(&self, byte: u8) {
            // A FIFO with as many bytes as slots is never full, so this does not block.
            let _ = (&self.write).write_all(&[byte]);
        }
    }

    impl Implicit {
        pub(super) fn new() -> Option<Implicit> {
            let (read, write) = std::io::pipe().ok()?;
            // SAFETY: `read` is an open descriptor this process owns, and no one else shares its description.
            let set = unsafe { libc::fcntl(read.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
            let implicit = Implicit { read, write };
            implicit.release();
            (set == 0).then_some(implicit)
        }

        pub(super) fn release(&self) {
            let _ = (&self.write).write_all(b"+");
        }
    }

    /// Opens a FIFO for reading and writing: the open never waits for another process, and the FIFO keeps its bytes.
    fn open_fifo(path: &Path) -> Option<(File, File)> {
        let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
        is_fifo(file.as_raw_fd()).then_some(())?;
        Some((file.try_clone().ok()?, file))
    }

    /// An inherited end of make's anonymous pipe, as a file description of our own: making the inherited one
    /// non-blocking would change it for make too. Only Linux can do this; elsewhere the pool is not joined.
    fn reopen(fd: RawFd, write: bool) -> Option<File> {
        if !cfg!(target_os = "linux") || fd < 0 || !is_fifo(fd) {
            return None;
        }
        let mut options = OpenOptions::new();
        options.read(!write).write(write).custom_flags(libc::O_NONBLOCK);
        options.open(format!("/proc/self/fd/{fd}")).ok()
    }

    /// Whether `fd` is open and a pipe. A `MAKEFLAGS` can outlive the descriptors it names.
    fn is_fifo(fd: RawFd) -> bool {
        // SAFETY: `stat` is plain data, and `fstat` only writes it; a descriptor that is not open is an error.
        unsafe {
            let mut stat: libc::stat = std::mem::zeroed();
            libc::fstat(fd, &mut stat) == 0 && stat.st_mode & libc::S_IFMT == libc::S_IFIFO
        }
    }

    pub(super) fn acquire(implicit: &Implicit, shared: &Shared) -> Kind {
        loop {
            let mut byte = [0u8];
            if matches!((&implicit.read).read(&mut byte), Ok(1)) {
                return Kind::Implicit;
            }
            match (&shared.read).read(&mut byte) {
                Ok(1) => return Kind::Shared(byte[0]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                _ => return Kind::Free,
            }
            let mut fds = [implicit.read.as_raw_fd(), shared.read.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            // SAFETY: `fds` is an array of two valid entries. A wake without a byte to read only loops.
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::Kind;
    use std::ffi::{CString, c_void};

    type Handle = *mut c_void;

    const INFINITE: u32 = u32::MAX;
    /// `SYNCHRONIZE | SEMAPHORE_MODIFY_STATE`: waiting for a slot and giving it back.
    const ACCESS: u32 = 0x0010_0000 | 0x0002;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateSemaphoreA(security: *const c_void, initial: i32, maximum: i32, name: *const i8) -> Handle;
        fn OpenSemaphoreA(access: u32, inherit: i32, name: *const i8) -> Handle;
        fn ReleaseSemaphore(semaphore: Handle, count: i32, previous: *mut i32) -> i32;
        fn WaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, milliseconds: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    struct Semaphore(Handle);

    // SAFETY: a semaphore's handle can be used from any thread.
    unsafe impl Send for Semaphore {}
    // SAFETY: the same.
    unsafe impl Sync for Semaphore {}

    impl Semaphore {
        fn new(initial: i32, maximum: i32, name: Option<&CString>) -> Option<Semaphore> {
            let name = name.map_or(std::ptr::null(), |name| name.as_ptr().cast());
            // SAFETY: the name is null or a NUL-terminated string that outlives the call.
            let handle = unsafe { CreateSemaphoreA(std::ptr::null(), initial, maximum, name) };
            (!handle.is_null()).then_some(Semaphore(handle))
        }

        fn release(&self) {
            // SAFETY: the handle is an open semaphore.
            unsafe { ReleaseSemaphore(self.0, 1, std::ptr::null_mut()) };
        }
    }

    impl Drop for Semaphore {
        fn drop(&mut self) {
            // SAFETY: the handle is open and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub(super) struct Shared {
        semaphore: Semaphore,
        name: String,
    }

    pub(super) struct Implicit(Semaphore);

    impl Shared {
        pub(super) fn create() -> Option<Shared> {
            let name = super::unique_name();
            let semaphore = Semaphore::new(0, super::MAX_SLOTS as i32, Some(&CString::new(name.as_str()).ok()?))?;
            Some(Shared { semaphore, name })
        }

        pub(super) fn open(auth: &str) -> Option<Shared> {
            let name = CString::new(auth).ok()?;
            // SAFETY: the name is a NUL-terminated string that outlives the call.
            let handle = unsafe { OpenSemaphoreA(ACCESS, 0, name.as_ptr().cast()) };
            (!handle.is_null()).then(|| Shared { semaphore: Semaphore(handle), name: auth.to_string() })
        }

        pub(super) fn auth(&self) -> Option<String> {
            Some(self.name.clone())
        }

        /// The name goes away with the last handle.
        pub(super) fn remove_name(&self) {}

        pub(super) fn release(&self, _byte: u8) {
            self.semaphore.release();
        }
    }

    impl Implicit {
        pub(super) fn new() -> Option<Implicit> {
            Semaphore::new(1, 1, None).map(Implicit)
        }

        pub(super) fn release(&self) {
            self.0.release();
        }
    }

    pub(super) fn acquire(implicit: &Implicit, shared: &Shared) -> Kind {
        let handles = [implicit.0.0, shared.semaphore.0];
        // SAFETY: both handles are open semaphores.
        match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) } {
            0 => Kind::Implicit,
            1 => Kind::Shared(b'+'),
            _ => Kind::Free,
        }
    }
}

/// A platform without processes to share a pool with (WebAssembly).
#[cfg(not(any(unix, windows)))]
mod none {
    use super::Kind;

    pub(super) struct Shared;
    pub(super) struct Implicit;

    impl Shared {
        pub(super) fn create() -> Option<Shared> {
            None
        }

        pub(super) fn open(_auth: &str) -> Option<Shared> {
            None
        }

        pub(super) fn auth(&self) -> Option<String> {
            None
        }

        pub(super) fn remove_name(&self) {}

        pub(super) fn release(&self, _byte: u8) {}
    }

    impl Implicit {
        pub(super) fn new() -> Option<Implicit> {
            None
        }

        pub(super) fn release(&self) {}
    }

    pub(super) fn acquire(_implicit: &Implicit, _shared: &Shared) -> Kind {
        Kind::Free
    }
}

#[cfg(all(test, any(unix, windows)))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    /// The most of `threads` workers per pool that ran at once.
    fn most_at_once(pools: &[&Pool], threads: usize) -> usize {
        let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|scope| {
            for pool in pools {
                for _ in 0..threads {
                    scope.spawn(|| {
                        for _ in 0..20 {
                            let _token = pool.acquire();
                            most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_micros(200));
                            running.fetch_sub(1, Ordering::SeqCst);
                        }
                    });
                }
            }
        });
        most.load(Ordering::SeqCst)
    }

    fn joined(pool: &Pool) -> Pool {
        Pool::join(&pool.shared.auth().unwrap()).expect("the pool can be joined")
    }

    #[test]
    fn one_process_never_uses_more_than_the_pool() {
        for size in [1, 3] {
            let pool = Pool::create(size).unwrap();
            assert!(most_at_once(&[&pool], 8) <= size);
            pool.remove_name();
        }
    }

    #[test]
    fn processes_share_one_pool_and_each_has_its_implicit_slot() {
        // Joining stands in for another process: each side has its own implicit slot beside the two shared tokens.
        let made = Pool::create(3).unwrap();
        let (a, b) = (joined(&made), joined(&made));
        assert!(most_at_once(&[&made, &a, &b], 4) <= 2 + 3);
        // With every token taken elsewhere, a process still works with its implicit slot.
        let _held: Vec<_> = (0..3).map(|_| made.acquire()).collect();
        assert_eq!(most_at_once(&[&a], 4), 1);
        made.remove_name();
    }

    #[test]
    fn a_pool_grows_only_where_it_was_made() {
        let made = Pool::create(1).unwrap();
        let other = joined(&made);
        other.raise_to(5);
        assert!(other.flags().is_none(), "a joined pool is already in the environment");
        assert!(made.flags().unwrap().starts_with("-j1 --jobserver-auth="));
        made.raise_to(3);
        made.raise_to(2);
        assert!(made.flags().unwrap().starts_with("-j3 "));
        // All three can be held at once.
        let _held: Vec<_> = (0..3).map(|_| made.acquire()).collect();
        made.remove_name();
    }

    #[test]
    fn a_pool_that_cannot_be_opened_is_not_joined() {
        assert!(Pool::join("fifo:/nonexistent/carrot-pool").is_none());
        #[cfg(unix)]
        for auth in ["-2,-2", "9998,9999", "nonsense", "fifo:/dev/null"] {
            assert!(Pool::join(auth).is_none(), "{auth}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn makes_anonymous_pipe_is_joined() {
        use std::io::Write;
        use std::os::fd::AsRawFd;
        let (read, mut write) = std::io::pipe().unwrap();
        write.write_all(b"ab").unwrap();
        let pool = Pool::join(&format!("{},{}", read.as_raw_fd(), write.as_raw_fd())).unwrap();
        assert!(most_at_once(&[&pool], 6) <= 3);
        let held: Vec<_> = (0..3).map(|_| pool.acquire()).collect();
        assert_eq!(held.iter().filter(|t| matches!(t.kind, Kind::Shared(b'a' | b'b'))).count(), 2);
    }
}
