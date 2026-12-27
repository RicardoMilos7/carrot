//! How much work runs at once (`spec/build-tool.md`, BT15-BT17).
//!
//! Every `carrot` process started below one command shares one pool of job slots, so together they use as many threads
//! as one of them would alone. The protocol is GNU make's jobserver, which Cargo also speaks: the outermost process
//! makes a pool of `n - 1` tokens and names it in `CARGO_MAKEFLAGS`; every process owns one more slot, its *implicit*
//! one, and takes a token from the pool for each further thread that works.
//!
//! A thread takes a slot with [`worker`] (or [`heavy_worker`], which also waits while memory is low) and gives it back
//! by dropping it. A thread that only waits for others it started does so inside [`waiting`], which gives its slot back
//! meanwhile. A process therefore never waits for a slot while one of its own threads holds one idle, so it always
//! finishes with its implicit slot alone.

pub mod memory;
mod pool;
mod priority;

pub use priority::lower_priority;

use pool::{Pool, Token};
use std::cell::RefCell;
use std::io::Write;
use std::marker::PhantomData;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The variable the pool is passed in. Cargo reads it first and sets it alone for build scripts, because GNU make
/// before 4.4 refuses a `MAKEFLAGS` that names a FIFO; a script passes it on to `make` itself.
const PASSED_IN: &str = "CARGO_MAKEFLAGS";

/// Where a pool made by an outer `make`, `cargo`, or `carrot` is looked for, in this order.
const FOUND_IN: [&str; 3] = [PASSED_IN, "MAKEFLAGS", "MFLAGS"];

/// How often a worker that waits for memory looks again.
const MEMORY_POLL: Duration = Duration::from_millis(50);

/// The process's pool. `None` when the platform has none: every worker then runs, as without a pool.
static POOL: OnceLock<Option<Pool>> = OnceLock::new();

/// How many workers of this process hold a [`heavy_worker`] slot.
static HEAVY: Mutex<usize> = Mutex::new(0);

/// Joins the pool the environment names, or makes one of `size` slots. The first call decides; a process that never
/// calls this (the language server) has no pool, and its workers never wait.
pub fn start(size: usize) {
    POOL.get_or_init(|| match auth_in_environment().and_then(|auth| Pool::join(&auth)) {
        Some(pool) => Some(pool),
        None => Pool::create(size.max(1)),
    });
}

/// Adds slots until this process's own pool has `size`. A pool that was joined belongs to someone else and keeps its
/// size.
pub fn raise_to(size: usize) {
    if let Some(Some(pool)) = POOL.get() {
        pool.raise_to(size);
    }
}

/// Removes the pool's name from the file system. Processes that already joined keep it.
pub fn finish() {
    if let Some(Some(pool)) = POOL.get() {
        pool.remove_name();
    }
}

/// Names this process's pool in the environment of a child that understands the protocol: a build script, `cargo`, or
/// another `carrot`. A pool this process joined is already in the environment the child inherits.
pub fn pass_to(command: &mut Command) {
    if let Some(Some(pool)) = POOL.get()
        && let Some(flags) = pool.flags()
    {
        command.env(PASSED_IN, flags);
    }
}

/// Removes the pool from the environment of a child that must not take slots from it: a user's own program.
pub fn hide_from(command: &mut Command) {
    for name in FOUND_IN {
        if std::env::var(name).is_ok_and(|value| auth_in(&value).is_some()) {
            command.env_remove(name);
        }
    }
}

fn auth_in_environment() -> Option<String> {
    FOUND_IN.iter().find_map(|name| auth_in(&std::env::var(name).ok()?))
}

/// The pool a `MAKEFLAGS` value names. The last one counts, as in make: a nested make appends its own.
fn auth_in(flags: &str) -> Option<String> {
    ["--jobserver-auth=", "--jobserver-fds="].iter().find_map(|option| {
        let word = flags.split_whitespace().rev().find_map(|word| word.strip_prefix(option))?;
        (!word.is_empty()).then(|| word.to_string())
    })
}

/// What a working thread holds.
struct Held {
    /// Dropping it gives the slot back.
    _token: Traced,
    _heavy: Option<Heavy>,
}

thread_local! {
    static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
}

/// A slot of the pool, held by the thread that took it until it is dropped.
#[must_use = "the slot is given back when it is dropped"]
pub struct Slot {
    /// Whether this is the thread's outer slot; one taken while holding another is the same slot.
    outer: bool,
    /// The slot belongs to its thread.
    _thread: PhantomData<*const ()>,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.outer {
            let held = HELD.with(|held| held.borrow_mut().take());
            drop(held);
        }
    }
}

/// Calls `read` with each of `items`, several at once, and gives the answers in order. It is for reading many small
/// files, where a thread mostly waits for the system, so the threads take no slot and there are few of them.
pub fn read_each<T: Sync, R: Send>(items: &[T], read: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const ITEMS_PER_THREAD: usize = 4;
    const MAX_THREADS: usize = 8;
    let next = AtomicUsize::new(0);
    let answers: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    let work = || {
        loop {
            let index = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(index) else { break };
            let answer = read(item);
            answers.lock().unwrap_or_else(PoisonError::into_inner).push((index, answer));
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..items.len().div_ceil(ITEMS_PER_THREAD).min(MAX_THREADS) {
            // This thread does the work of one that does not start.
            let _ = std::thread::Builder::new().spawn_scoped(scope, work);
        }
        work();
    });
    let mut answers = answers.into_inner().unwrap_or_else(PoisonError::into_inner);
    answers.sort_unstable_by_key(|(index, _)| *index);
    answers.into_iter().map(|(_, answer)| answer).collect()
}

/// Waits for a slot of the pool. A thread that already holds one does not take another.
pub fn worker() -> Slot {
    take(false)
}

/// [`worker`] for work that needs a lot of memory (a code generation unit, a program). While memory is low it waits
/// until no other such worker of this process runs, so one always does.
pub fn heavy_worker() -> Slot {
    take(true)
}

fn take(heavy: bool) -> Slot {
    let outer = HELD.with(|held| held.borrow().is_none());
    if outer {
        // The memory comes first: a worker that waits for it holds no slot.
        let heavy = heavy.then(Heavy::when_memory_allows);
        let held = Held { _token: Traced::take(), _heavy: heavy };
        HELD.with(|cell| *cell.borrow_mut() = Some(held));
    }
    Slot { outer, _thread: PhantomData }
}

/// Runs `wait`, which only waits for other threads, without this thread's slot, and takes a slot again afterwards.
pub fn waiting<T>(wait: impl FnOnce() -> T) -> T {
    let Some(held) = HELD.with(|held| held.borrow_mut().take()) else { return wait() };
    let heavy = held._heavy.is_some();
    drop(held);
    let result = wait();
    // The work already started, and finishing it is what frees its memory, so this does not wait for memory.
    let held = Held { _token: Traced::take(), _heavy: heavy.then(Heavy::now) };
    HELD.with(|cell| *cell.borrow_mut() = Some(held));
    result
}

/// One running heavy worker.
struct Heavy;

impl Heavy {
    fn when_memory_allows() -> Heavy {
        let mut waited = false;
        loop {
            {
                let mut running = HEAVY.lock().unwrap_or_else(|e| e.into_inner());
                if *running == 0 || memory::may_start(*running, memory::state()) {
                    *running += 1;
                    return Heavy;
                }
            }
            // What finished work freed may still be with the allocator.
            if !std::mem::replace(&mut waited, true) {
                memory::release_unused();
            }
            std::thread::sleep(MEMORY_POLL);
        }
    }

    fn now() -> Heavy {
        *HEAVY.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        Heavy
    }
}

impl Drop for Heavy {
    fn drop(&mut self) {
        *HEAVY.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
    }
}

/// A token whose time in use is recorded when `CARROT_JOBS_TRACE` names a file: one line `<nanoseconds> +1` when it is
/// taken and `<nanoseconds> -1` before it is given back. The tests of the pool read it.
struct Traced(#[allow(dead_code)] Option<Token<'static>>);

impl Traced {
    fn take() -> Traced {
        let token = POOL.get().and_then(|pool| pool.as_ref()).map(|pool| pool.acquire());
        trace("+1");
        Traced(token)
    }
}

impl Drop for Traced {
    fn drop(&mut self) {
        trace("-1");
    }
}

fn trace(change: &str) {
    static FILE: OnceLock<Option<std::fs::File>> = OnceLock::new();
    let file = FILE.get_or_init(|| {
        let path = std::env::var_os("CARROT_JOBS_TRACE").filter(|path| !path.is_empty())?;
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
    });
    if let Some(mut file) = file.as_ref() {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let _ = file.write_all(format!("{now} {change}\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_each_answers_in_order_however_many_items_there_are() {
        for count in [0, 1, 5, 100] {
            let items: Vec<usize> = (0..count).collect();
            assert_eq!(read_each(&items, |i| i * 2), items.iter().map(|i| i * 2).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_last_pool_named_in_the_flags_counts() {
        assert_eq!(auth_in("-j8 --jobserver-auth=fifo:/tmp/x"), Some("fifo:/tmp/x".into()));
        assert_eq!(auth_in(" -j --jobserver-fds=3,4 --jobserver-auth=3,4"), Some("3,4".into()));
        assert_eq!(auth_in("--jobserver-auth=1,2 --jobserver-auth=5,6"), Some("5,6".into()));
        assert_eq!(auth_in("--jobserver-fds=3,4"), Some("3,4".into()));
        assert_eq!(auth_in("-j8 -k"), None);
        assert_eq!(auth_in("--jobserver-auth="), None);
    }

    /// The process's one pool, so everything that needs it is one test.
    #[test]
    fn slots_are_shared_nested_and_returned() {
        start(2);
        let (running, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let work = || {
            let _slot = worker();
            let _same = heavy_worker();
            most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(5));
            running.fetch_sub(1, Ordering::SeqCst);
        };
        std::thread::scope(|scope| (0..8).for_each(|_| drop(scope.spawn(work))));
        assert!(most.load(Ordering::SeqCst) <= 2);

        // More threads than slots, each waiting for threads that need a slot themselves.
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let _slot = heavy_worker();
                    waiting(|| std::thread::scope(|inner| (0..3).for_each(|_| drop(inner.spawn(work)))));
                });
            }
        });

        // A worker that panics gives its slot back: afterwards both can be held at once.
        let panicked = std::thread::spawn(|| {
            let _slot = heavy_worker();
            panic!("expected by the test");
        });
        assert!(panicked.join().is_err());
        let both = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    let _slot = worker();
                    both.wait();
                });
            }
        });
        assert_eq!(*HEAVY.lock().unwrap(), 0);

        let mut child = Command::new("child");
        pass_to(&mut child);
        let passed = child.get_envs().any(|(name, value)| {
            name == PASSED_IN && value.is_some_and(|v| v.to_string_lossy().contains("--jobserver-auth="))
        });
        assert!(passed || cfg!(not(any(unix, windows))));
        finish();
    }
}
