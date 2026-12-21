# affinity

A native-thread affinity checkpoint for #1354. Linux snapshots CPU masks
through `sched_getaffinity`, including sparse IDs and cgroup restrictions,
and supports setting the calling thread's mask. The package also reports
`sched_getcpu`/`getcpu` samples and Linux sysfs CPU/NUMA distance topology.

The portable `CoreSet` represents up to 4,096 CPUs and parses Linux range lists.
A task can migrate between native threads: pinning is a thread operation only.
Windows processor groups, macOS affinity hints, scheduler worker policy and
NUMA allocators are not implemented. Unsupported operations return an explicit
error (macOS reports node zero).

    carrot test packages/affinity
