//! Checking independent bodies on several threads. The results come back in body order, so what a program reports does
//! not depend on how many threads there were.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// The most threads the checks use, or 0 for the default ([`set_jobs`]).
static JOBS: AtomicUsize = AtomicUsize::new(0);

/// What the checks use when nobody asked for a number: more threads gain little and each costs memory.
const DEFAULT_JOBS: usize = 8;

/// The fewest bodies worth a thread: starting one costs as much as checking a few of them.
const BODIES_PER_JOB: usize = 64;

/// The stack of a worker, as large as the one the driver gives the compiler: the checks recurse over the bodies. Only
/// the part a thread touches takes memory.
const STACK: usize = 1 << 30;

/// Sets how many threads the memory checks may use: 1 keeps them on the caller's thread, and 0 is the default (the
/// machine's parallelism, up to 8). The results are the same for every value.
pub fn set_jobs(jobs: usize) {
    JOBS.store(jobs, Ordering::Relaxed);
}

fn jobs() -> usize {
    match JOBS.load(Ordering::Relaxed) {
        0 => thread::available_parallelism().map_or(1, |n| n.get()).min(DEFAULT_JOBS),
        jobs => jobs,
    }
}

/// Read-only access to the program's tables for the workers.
///
/// The tables are not `Sync` as types: they are [`carrot_tir::LazyVec`]s whose entries a library's decoder makes on
/// first read, and the decoders hold `Rc` state. Sharing them is sound for the reason it is in `carrot_codegen`
/// (`partition::Shared`): the program is borrowed shared while the workers run, everything inside it is `Sync` or
/// lazy, and with [`carrot_tir::lazy::shared_readers`] an entry not made yet is made under the loading lock, one thread
/// at a time, which is the only time the decoders' `Rc` state is touched. A worker must not clone a lazy table or value.
struct Shared<C>(C);

impl<C: Copy> Shared<C> {
    /// The shared value. A method, so a worker's closure captures the whole wrapper and not the field.
    fn get(&self) -> C {
        self.0
    }
}

// SAFETY: see the type's documentation; `map` is only given shared references to a program's tables.
unsafe impl<C> Sync for Shared<C> {}

/// `work(tables, 0)`, ..., `work(tables, n - 1)`, in order. The calls are independent and may run on several threads.
/// `tables` must hold nothing but shared references to the tables of the program ([`Shared`]).
pub(crate) fn map<C: Copy, T: Send>(tables: C, n: usize, work: impl Fn(C, usize) -> T + Sync) -> Vec<T> {
    map_with(jobs().min(n / BODIES_PER_JOB), tables, n, work)
}

fn map_with<C: Copy, T: Send>(jobs: usize, tables: C, n: usize, work: impl Fn(C, usize) -> T + Sync) -> Vec<T> {
    if jobs <= 1 {
        return (0..n).map(|k| work(tables, k)).collect();
    }
    let shared = Shared(tables);
    let next = AtomicUsize::new(0);
    // Bodies differ a lot in size, so each worker takes the next one nobody has.
    let run = || {
        let _slot = carrot_jobs::worker();
        let mut done = Vec::new();
        loop {
            let k = next.fetch_add(1, Ordering::Relaxed);
            if k >= n {
                return done;
            }
            done.push((k, work(shared.get(), k)));
        }
    };
    let _readers = carrot_tir::lazy::shared_readers();
    let mut found: Vec<Option<T>> = (0..n).map(|_| None).collect();
    let scoped = || {
        thread::scope(|scope| {
            // The caller works too, so a thread that cannot be started only makes the run slower.
            let workers: Vec<_> = (1..jobs)
                .map_while(|_| {
                    thread::Builder::new().name("carrot-check".into()).stack_size(STACK).spawn_scoped(scope, run).ok()
                })
                .collect();
            let mut keep = |done: Vec<(usize, T)>| done.into_iter().for_each(|(k, value)| found[k] = Some(value));
            keep(run());
            for worker in workers {
                match worker.join() {
                    Ok(done) => keep(done),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
        })
    };
    carrot_jobs::waiting(scoped);
    found.into_iter().map(|value| value.expect("every body was checked")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_back_in_order_whatever_the_number_of_threads() {
        let expected: Vec<usize> = (0..1000).map(|k| k * 3).collect();
        for jobs in [0, 1, 2, 7] {
            assert_eq!(map_with(jobs, 3, 1000, |factor, k| k * factor), expected, "{jobs} threads");
        }
        assert!(map_with(4, (), 0, |(), k| k).is_empty());
    }

    #[test]
    #[should_panic(expected = "body 500")]
    fn a_worker_panic_keeps_its_message() {
        map_with(4, (), 1000, |(), k| assert!(k != 500, "body {k}"));
    }
}
