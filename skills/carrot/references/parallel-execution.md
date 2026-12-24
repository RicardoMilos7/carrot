# Parallel Execution and Blocking I/O

## CPU Work on the Task Scheduler

Use `std.parallel` for CPU-bound transformations and reductions, or
`task.scope` when you need to choose the number or size of work units. Tasks
share a scheduler with one worker per processor by default, clamped to 2–64.
Call `task.set_workers(n)` before the first task to set the worker count. A
pipeline uses scoped tasks on that same scheduler. When a pipeline inside a
task waits for its scope, it parks the caller and frees the worker to run
other tasks.

Pipeline splitting (PR4) runs inline for up to 32 source positions or with one
configured worker. Otherwise it targets `min(workers * 4, 64)` chunks with a
nominal minimum chunk size of 32. The last chunk may be shorter. The earlier
fixed 1,024-position floor could give 2,000 files just two chunks. For a small
number of expensive CPU jobs, split the input yourself and spawn one scoped
task per subdivision. Borrowed inputs and disjoint output locals must outlive
the scope body. [Chunking change (#1421)](https://github.com/RicardoMilos7/carrot/issues/1421)

```carrot
fn sum_range(start: i32, end: i32): i32 {
    let mut sum = 0
    for n in start..end {
        sum = sum + n
    }
    sum
}

test "scoped tasks combine partial results" {
    let mut left = 0
    let mut right = 0
    task.scope(|s| {
        s.spawn(|| { left = sum_range(0, 5) })
        s.spawn(|| { right = sum_range(5, 10) })
    })
    assert_eq(left + right, 45)?
}
```

Use `par_iter().map(...)` when you can borrow the input (`T: Sync`). Use
`par_into_iter()` to move `T: Send` items. Its current implementation moves
items to a single `List<Option<T>>` buffer and takes disjoint slots without
per-item locks. Older releases used one `Mutex<Option<T>>` per item. The
borrowed path avoids the staging buffer in either implementation.
[Owned iteration change (#1422)](https://github.com/RicardoMilos7/carrot/issues/1422)

## Blocking Work on OS Threads

Use `thread.spawn` for batches of blocking work such as reading many files,
hashing from disk, or waiting on external processes. File operations inside a
task use `offload` to park the task and run the operation on the reactor's
helper pool, which has at most four threads on Windows. The reactor source
reports about 100 µs per round trip. `fs.read` opens the file, looks up
metadata by path, and reads until EOF. Those operations can each incur a
round trip. Socket readiness APIs can park through the reactor directly.

Batch related calls when an API can do the work in one operation. For example,
`fs.copy_file` opens the files separately, then sends the entire byte-copy
loop (`copy_fds`) through one `offload` call.

An OS thread started with `thread.spawn` has its own stack and runs outside
the task scheduler. Scheduler workers set thread-local state that
`reactor.offload` checks through `in_task()`. On a plain OS thread, the
offloaded closure runs inline without a helper-pool trip or task park/wake.
That thread can block in the kernel while its siblings continue. A pipeline
or `task.scope` started from an OS thread still uses the task scheduler for
the work it spawns. This lets a program use OS threads for a read phase and
tasks for a later CPU phase.

- `thread.spawn` requires a `Send` `FnOnce(): T` closure and a `Send` result.
  The closure must own its captures; a borrowed `&Filter` capture fails with
  `E0171`. Move an owned batch in, clone small config, or pass a `Shared<T>`
  handle for read-only rules.
  [Sharing immutable config and rule sets](./memory-and-errors.md#sharing-immutable-config-and-rule-sets)
- `thread.scope(|s| { s.spawn(|| ...) })` starts OS threads that **may borrow
  locals** and joins them all before it returns.
- `thread.pool(n)` keeps `n` OS threads for several phases. `pool.map(&items, f)`
  returns results in input order and hands out batches dynamically, so uneven
  work is balanced; `pool.for_each`, `pool.submit`, and `pool.scope` also exist.
- `par_iter().on_threads(n)` runs a `std.parallel` pipeline on scoped OS threads,
  for a blocking pipeline.
- `thread.available_parallelism()` is the processor count; `task.workers()` is
  the task scheduler's worker count.
- `Thread<T>.join()` blocks the caller, so do not join on a task worker.
  `try_join()` and `join_timeout(d)` return an `Option`.

```carrot
fn main() {
    let texts = List.from([String.from("a b"), String.from("c"), String.from("d e f")])
    let pool = thread.pool(thread.available_parallelism())
    let words = pool.map(&texts, |t| t.split_whitespace().count())
    println("{words:?}")

    let mut left: usize = 0
    let mut right: usize = 0
    thread.scope(|s| {
        s.spawn(|| { left = texts[0].len() })
        s.spawn(|| { right = texts[2].len() })
    })
    println("{left + right}")
}
```

In the `lines` code counter's counting phase, changing a `par_into_iter()`
pipeline to 16 OS threads processing contiguous chunks took a 2,000-file tree
from about 701 ms to 158 ms with identical output. Each thread returned its
own results, which the main thread joined in source order.
[Workload measurements (#1420)](https://github.com/RicardoMilos7/carrot/issues/1420)

## Dynamic Batches for Uneven File Sizes

With fixed contiguous chunks, one chunk of large files keeps a worker busy after
the others finish. Prefer `pool.map` or `pool.for_each`, which claim batches from
an atomic ticket. Write that loop by hand only when each worker needs its own
state: share the input and an `AtomicUsize`, claim with
`ticket.get().fetch_add(batch)`, keep the source index with each result, and
merge once per batch.

## Channels, Locks, and Cancellation

- `Channel<T>.unbounded()` or `.bounded(n)`; clone it for each sender. `recv()`
  is `None` once the channel is closed and empty, and `send` gives the value back
  in `Err` when it is closed. A channel carries owned values (`E0120` for a view).
- `Shared.new(Mutex.new(v))` is shared mutable state. `lock` takes a closure
  (`m.get().lock(|v| { *v += 1 })`); there is no guard to keep. Do not call
  something that waits, or locks again, inside it.
- A counter or a flag is a `Shared<AtomicI64>` or `Shared<AtomicBool>`.
- `task.scope_with_token(&token, ...)` shares a `task.CancellationToken`.
  `task.with_timeout(d, op)` gives `None` when time runs out, but an operation
  that has started may still finish.
- `std.concurrency` has `WorkerPool`, `TaskGroup`, `Semaphore`, `Broadcast`,
  `Watch`, `OnceCell`, `TokenBucket`, and `RetryPolicy`: look there before you
  write one.

```carrot
fn main() {
    let results = Channel<usize>.unbounded()
    let done = Shared.new(Mutex.new(0))
    let mut handles = List<JoinHandle<()>>.new()
    for part in 0..3 as usize {
        let out = results.clone()
        let finished = done.clone()
        handles.push(task.spawn(|| {
            let _ = out.send(part * 10)
            finished.get().lock(|n| { *n += 1 })
        }))
    }
    for handle in handles.into_iter() {
        handle.join()
    }
    results.close()
    let mut total: usize = 0
    while let Option.Some(value) = results.recv() {
        total += value
    }
    println("{total} from {done.get().lock(|n| *n)} tasks")
}
```
