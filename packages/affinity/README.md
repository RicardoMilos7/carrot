# affinity

A native-thread affinity checkpoint for #1354. Linux snapshots CPU masks
through `sched_getaffinity`, including sparse IDs and cgroup restrictions,
and supports setting the calling thread's mask. The package also reports
`sched_getcpu`/`getcpu` samples and Linux sysfs CPU/NUMA distance topology.
`nodes()` reports optional node memory counts in bytes: Linux total and free,
Windows free or zeroed pages, and macOS total physical memory for node zero.
Use `distance_between(topology.as_slice(), from_id, to_id)` with the full,
unchanged snapshot to look up a directional distance without confusing
sparse node IDs with row offsets. Linux rejects an inconsistent online-node
snapshot rather than returning partial distances.

The portable `CoreSet` represents up to 4,096 CPUs and parses Linux range lists.
A task can migrate between native threads: pinning is a thread operation only.
Win64 supports current-thread processor groups, current CPU/node samples,
multi-group NUMA node masks on current Windows (legacy single-group node
masks on older Windows), and single-group process masks. If a Win64 process
uses several groups, `process_groups()` reports their IDs and
`process_mask_in_primary_group()` reports only the process mask scoped to the
calling thread's primary group, if Windows supplies it. Do not treat either
as the process's complete hard mask. Windows distance
rows are available only when a valid ACPI SLIT firmware table maps
unambiguously to every reported node; missing or ambiguous rows stay empty. macOS
returns one synthetic node and offers the native affinity-tag hint, not
hard pinning.

On Win64, CPU Set preferences are a softer option than hard affinity.
`cpu_set_candidates` reports a topology snapshot of CPUs with assignable CPU
Sets, not the current hard mask. `current_thread_cpu_preferences` returns the
calling native thread's explicit selection, or `None` if it inherits the
process default. `set_current_thread_cpu_preferences` takes the same logical
IDs as `CoreSet`; an empty set clears the override. Hard affinity can override
a preference, and these APIs do not pin tasks or change process policy.
Older Windows without the CPU Sets API reports `Unsupported`.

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
with `mbind`. Use `allowed_memory_nodes()` to list the calling native
thread's Linux cpuset memory nodes before selecting them. This is separate
from the system-wide `nodes()` catalog: a container may be allowed to
allocate on only some of those nodes. A snapshot does not reserve memory
or guarantee future placement. Windows and macOS report `Unsupported`
for this Linux-specific allowlist. Win64 `on_node` specifies a preferred
node. For large Win64
buffers, `NodeAllocator.interleaved_preferred` rotates preferred nodes across a
contiguous buffer, using 1 MiB stripes by default. Windows can still satisfy
a page fault with memory from another node. To change the stripe size, pass
`stripe_bytes` as a multiple of the system allocation granularity (normally
64 KiB); requests are limited to 65,536 stripes per allocation. Hosts without
VirtualAlloc2 return `Unsupported`. No silent fallback: handle constructor
failure and use a fallible container allocation when needed.

```carrot
use affinity

fn try_striped_buffer(nodes: [u32]): Result<List<u8, affinity.NodeAllocator>> {
    let policy = affinity.NodeAllocator.interleaved_preferred(nodes, stripe_bytes: 2 * 1024 * 1024)?
    Result.Ok(List<u8, affinity.NodeAllocator>.try_with_capacity_in(8 * 1024 * 1024, policy)?)
}
```

Linux's native round-trip checks actual bound-page placement and preserves
contents during growth when allowed. The interleave test independently reads
the installed regional policy and nodemask, rather than assuming a pattern of
physical page placement. The Win64 smoke test exercises reads, writes and growth
across a stripe boundary. A separate working-set sample can report resident
physical NUMA nodes, but an observed placement is not a guarantee.
Windows x64/ARM64 and macOS
x64/ARM64 type-checks passed; native non-Linux behavior remains unverified.
The Linux scheduler tests verify a shared mask, two distinct pinned
workers, and rejection of a pin request after startup.

    carrot test packages/affinity

Run `python3 tests/check_affinity.py --help` to see native acceptance gates.
Use `--expect-platform`, `--expect-arch`, and repeatable `--require` flags to
make the checks you need fail when hardware or OS policy prevents verification.
Placement requirements distinguish selecting two nodes from observing pages on
two nodes.
