# affinity

A native-thread affinity checkpoint for #1354. Linux snapshots CPU masks
through `sched_getaffinity`, including sparse IDs and cgroup restrictions,
and supports setting the calling thread's mask. The package also reports
`sched_getcpu`/`getcpu` samples and Linux sysfs CPU/NUMA distance topology.
`nodes()` reports optional node memory counts in bytes: Linux total and free,
Windows free or zeroed pages, and macOS total physical memory for node zero.

The portable `CoreSet` represents up to 4,096 CPUs and parses Linux range lists.
A task can migrate between native threads: pinning is a thread operation only.
Win64 supports current-thread processor groups, current CPU/node samples,
multi-group NUMA node masks on current Windows (legacy single-group node
masks on older Windows), and single-group process masks. Windows distance
rows are available only when a valid ACPI SLIT firmware table maps
unambiguously to every reported node; missing or ambiguous rows stay empty. macOS
returns one synthetic node and offers the native affinity-tag hint, not
hard pinning.

Use `thread_affinity(&worker)` and `set_thread_affinity(&worker, &set)` on
a live dedicated `thread.spawn` handle on Linux or Win64. The worker must
still be running when pinned; for deterministic startup, have it wait on
a channel until the caller applies the mask. Pooled jobs do not own a native
thread. Finished dedicated handles return `Finished` without attempting
to open an OS thread.

```carrot
use affinity
use std.channel.Channel

fn main(): Result<()> {
    let gate: Channel<()> = Channel.bounded(1)
    let signal = gate.clone()
    let worker = thread.spawn(|| {
        let _ = signal.recv()
        affinity.current_cpu()
    })
    let applied = match affinity.thread_affinity(&worker) {
        Result.Ok(current) => {
            let mut selected = affinity.CoreSet.new()
            let _ = selected.add(current.ids()[0])
            affinity.set_thread_affinity(&worker, &selected)
        }
        Result.Err(why) => Result.Err(why),
    }
    gate.send(()).unwrap()
    let cpu = worker.join()
    if applied.is_ok() {
        let sampled = cpu?
        println("Worker ran on CPU {sampled}")
    }
    Result.Ok(())
}
```

Call `pin_scheduler_workers` before using the task scheduler. On Linux and
Win64, SharedSet restricts all workers to the chosen set and keeps the
configured worker count. OnePerCore creates and pins exactly one worker per
selected CPU. On Windows, a shared set must fit one processor group. This
constrains worker threads, not individual tasks. An OS refusal during a
worker's startup aborts rather than letting it run unrestricted.

Linux `NodeAllocator` binds to one node or interleaves over a bounded set
with `mbind`. Win64 `on_node` specifies a preferred node, which is not a
placement guarantee. Linux's native round-trip checks actual placement and
preserves contents during growth, when allowed. Windows x64/ARM64 and macOS
x64/ARM64 type-checks passed; native non-Linux behavior remains unverified.
The Linux scheduler tests verify a shared mask, two distinct pinned
workers, and rejection of a pin request after startup.

    carrot test packages/affinity
