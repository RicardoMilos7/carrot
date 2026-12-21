# affinity

A native-thread affinity checkpoint for #1354. Linux snapshots CPU masks
through `sched_getaffinity`, including sparse IDs and cgroup restrictions,
and supports setting the calling thread's mask. The package also reports
`sched_getcpu`/`getcpu` samples and Linux sysfs CPU/NUMA distance topology.

The portable `CoreSet` represents up to 4,096 CPUs and parses Linux range lists.
A task can migrate between native threads: pinning is a thread operation only.
Win64 supports current-thread processor groups, current CPU/node samples,
legacy per-group NUMA node masks and single-group process masks. macOS
returns one synthetic node and offers the native affinity-tag hint, not
hard pinning.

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
