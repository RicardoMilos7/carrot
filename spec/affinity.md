# Thread affinity and NUMA snapshots

Stage 3 issue #1354. This describes the `affinity` package and its scheduler integration.

- **AF1. CPU masks.** A `CoreSet` represents logical IDs 0–4095. The range
  parser accepts comma-separated decimal IDs and inclusive ranges such as
  `0-3,8`. Duplicate IDs collapse. Reversed, invalid, and out-of-range values
  are rejected. `ids()` returns ascending logical IDs, not ordinal positions
  in an allowed subset.
- **AF2. Linux calling-thread operations.** `available()` reads the process
  leader's effective mask; `current_thread()` reads the native caller's
  mask. Setting an empty mask is an error. The kernel can intersect any
  nonempty request with its cgroup and online CPU rules; use
  `current_thread()` to observe the effective result. No task is pinned:
  a scheduler may move it between native threads.
- **AF3. Sampling.** Linux `current_cpu()` and `current_node()` are instantaneous
  scheduler samples, not reservations. Linux NUMA topology uses the sysfs
  online-node list for both rows and columns, including sparse IDs and
  memory-only nodes. The kernel's rows enumerate online nodes in ascending
  order. The package checks each row's width and samples the online list
  again; a missing, malformed, or detectably changing snapshot is retried
  once, then returns `System` rather than a partial matrix. This is a
  best-effort snapshot, not an OS-atomic hotplug transaction.
  `distance_between(snapshot, from, to)` uses IDs in the original
  `nodes()` list and returns `None` if an ID or full distance row is absent.
  `Node.memory`
  reports Linux `MemTotal` and `MemFree` in bytes (not reclaimable memory),
  Windows available free/zero pages, and total physical memory for the
  macOS synthetic node zero. Unavailable counts are `None`, not zero;
  other unsupported native operations return `Unsupported`.
- **AF4. Linux allocations.** A `NodeAllocator` requests either a one-node
  bind or interleave across explicitly chosen nodes. It owns anonymous
  mappings governed by the selected kernel policy. A constructor probe
  reports a kernel refusal. A later allocation can return null, and
  allocation refusal never falls back to another policy. Resize allocates
  and binds a new region before copying data or freeing the old mapping.
  `allowed_memory_nodes()` separately samples the calling native thread's
  cpuset allowance with [`get_mempolicy(MPOL_F_MEMS_ALLOWED)`](https://man7.org/linux/man-pages/man2/get_mempolicy.2.html).
  It returns ascending, possibly sparse IDs in the allocator's bounded
  0–1023 ID space. An unavailable or unsupported query fails explicitly;
  it does not invent node zero or substitute a host topology or task's CPU
  set. Allowed nodes can change, and the snapshot is not a reservation.
- **AF5. Win64 behavior.** Group/number maps to `group * 64 + number`.
  Current-thread queries and setting use group APIs, and a set spanning
  multiple groups is rejected. Legacy process-wide queries report
  unsupported for multi-group processes. `process_groups()` reports the
  actual group assignments without inferring which processors in each are
  allowed. `process_mask_in_primary_group()` exposes the separately reported
  process mask in the calling thread's primary group, not a global mask or the
  thread's own mask. It rejects zero masks, masks inconsistent with the system
  mask, and group membership changes detected during sampling. See
  [GetProcessAffinityMask](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getprocessaffinitymask).
  NUMA nodes include all processors
  when Windows exports the group-aware node mask API. Older versions only
  report the group returned by the legacy query. An optional ACPI SLIT
  firmware snapshot provides directional distances in returned node order
  only when at most 1,024 localities have a valid table and every reported
  node maps to exactly one proximity domain. Missing, duplicate, malformed,
  or ambiguous firmware data leaves each distance row empty. These distances
  are firmware estimates, not measured latencies. Windows allocation is
  advisory preferred-node allocation, not strict binding.
- **AF6. macOS behavior.** Exposes a synthetic one-node topology and a
  thread affinity-tag hint. It does not expose hard affinity.
- **AF7. Scheduler workers.** Linux and Win64 accept `pin_scheduler_workers`
  before any scheduler use. SharedSet restricts each worker to the same
  mask and does not change the worker count. OnePerCore makes one worker
  per selected CPU. Windows SharedSet must fit one processor group.
  The initialization hook applies and checks the requested mask on each
  native thread before it runs a task. A later OS refusal aborts instead
  of starting an unrestricted worker. The scheduler still moves tasks
  between its workers. macOS does not support hard scheduler affinity.
  Before startup a successful install replaces and releases any previous native
  worker plan. A failed allocation reports `AllocationFailed` and leaves the
  previous plan intact.
- **AF8. Dedicated handles.** `thread_affinity(&handle)` and
  `set_thread_affinity(&handle, &set)` operate on a dedicated, running
  `thread.spawn` handle on Linux and Win64. If it is still starting, the
  call waits for OS-thread initialization (not completion). On supported
  platforms a finished or joined dedicated thread returns `Finished`.
  Pooled jobs and unsupported platforms return `Unsupported`. No
  native identifier is exposed. Windows queries report the primary
  processor group, and setting affinity restricts the thread to one
  group; Linux may intersect it with the allowed CPUs.
- **AF9. Win64 advisory striped allocations.** Use
  `NodeAllocator.interleaved_preferred(nodes, stripe_bytes: 0)` to cycle preferences in
  supplied order across contiguous, independently committed private stripes.
  The node list must be nonempty, contain distinct IDs below 1,024, and refer
  to nodes available through the Windows NUMA APIs. A stripe is at least one
  native allocation granularity; nonzero sizes must be a multiple of that
  granularity. Zero selects 1 MiB or the granularity, whichever is greater.
  The final stripe rounds up to a page. Requests over 65,536 stripes, or
  requests that cannot round safely, return null. The dynamically resolved
  [VirtualAlloc2 API](https://learn.microsoft.com/en-us/windows/win32/api/memoryapi/nf-memoryapi-virtualalloc2)
  reserves a placeholder without creating an address-space gap, then replaces
  each stripe with a private allocation carrying a preferred-node parameter.
  The OS can use memory on other nodes; neither strict physical interleave nor
  page-by-page placement is promised. If the API is absent, the constructor
  returns `Unsupported`; it also probes two small stripes and returns
  `System` if Windows refuses. A failed allocate rolls back every owned
  range, never falls back to one node or unstriped memory, and leaves the old
  allocation intact if resizing. The Linux `interleaved` constructor is
  unchanged and still returns `Unsupported` on Win64 and macOS. macOS does
  not offer advisory stripes or hard affinity.
- **AF10. Win64 soft CPU Set preferences.** `cpu_set_candidates()`
  enumerates logical CPUs with an unambiguous corresponding Windows CPU Set
  ID, excluding sets currently reserved for other processes. It is not the
  scheduler's effective or hard-allowed mask. The bounded topology parser
  uses the documented variable record lengths and rejects duplicate CPU Set
  IDs, ambiguous logical CPU mappings, malformed lengths and logical CPU IDs
  outside the supported range. `current_thread_cpu_preferences()` describes
  explicit CPU Sets on the calling thread only, not process defaults or
  observed execution; `None` means inherited. The read fails rather than
  reporting an incomplete set when an ID is absent from the topology snapshot.
  `set_current_thread_cpu_preferences(&set)` maps logical IDs back to native
  IDs and rejects unknown or exclusively reserved CPUs before changing the
  calling thread. An empty set clears the override, allowing any process
  default to apply. These operations do not change hard thread or process
  affinity, choose task placement, or provide a scheduling guarantee. Windows
  can disregard preferences that conflict with hard affinity or its own
  policies. The package resolves these optional Win32 APIs at runtime and
  returns `Unsupported` when unavailable.
  See [Windows CPU Sets](https://learn.microsoft.com/en-us/windows/win32/procthread/cpu-sets).

Verification: `carrot test packages/affinity` runs the sparse-mask fixtures and
checks actual pinning and restoration on the calling Linux test thread.
A gated dedicated worker also verifies that a handle pins only that worker,
that completion prevents further operations, and that pool jobs are refused.
It also samples a one-worker shared scheduler, verifies two separate
workers are pinned to distinct cores, and checks startup-only configuration.

The NUMA test samples the allocated page with get_mempolicy when allowed
and verifies data preservation across a grow operation. A second Linux test
queries the VMA's actual interleave mode and selected nodemask, choosing two
memory-bearing nodes if available in the process's allowed set. It reports
a skip if the OS does not allow the NUMA policy or inspection, and does not
mistake an installed policy for a physical-page placement guarantee. It
also uses mincore after freeing the region to check each mapped page is
gone independently of the heap leak checker. The advisory-stripe
tests use a fake virtual-address ledger on every platform to verify ordered
preferences, rounded sizes, and exact cleanup after each possible reservation
step fails. On Win64 a smoke test exercises native placeholder replacement and
reads/writes across stripe boundaries before and after a grow. On hosts with
two eligible memory nodes it requests both preferences. An optional
[working-set snapshot](https://learn.microsoft.com/en-us/windows/win32/api/psapi/nf-psapi-queryworkingsetex)
reports resident pages' observed NUMA nodes where the six-bit IDs represent
the host topology. It does not assert physical placement. CPU Set fixtures cover sparse group mappings,
unknown record types, reserves owned by another process, duplicate IDs and
logical processors, truncated buffers, and changes between sizing calls.
The Windows smoke test applies and restores a preference on its own test
thread and checks that the hard mask did not change; it makes no assumptions
about where Windows actually schedules that thread.

To require native evidence instead of letting an unavailable capability skip,
run `tests/check_affinity.py` with an expected platform/ABI and one or more
`--require` flags (see `--help` for the full list). A requirement passes only
when the named test reports the corresponding verification in both profiles.
For example, on a native Linux ARM64 runner:

```sh
python3 tests/check_affinity.py --carrot /absolute/path/to/carrot \
  --expect-platform Linux --expect-arch aarch64 \
  --require linux-hard-affinity --require linux-numa-bind \
  --require linux-numa-topology --require linux-numa-allowed-memory \
  --require linux-numa-interleave-policy --require linux-numa-release
```

The standard Linux ARM64 CI VM requires hard pinning, a NUMA topology
snapshot, and the real memory allowlist in both profiles. The allowlist
step compares the query with the calling thread's independent procfs
status. Its logs distinguish those
requirements from optional NUMA allocation and residency checks, which
may still skip when the runner exposes one node or restricts its policy.
The native macOS ARM64 CI job positively verifies the documented
unsupported hard-affinity result. The public Windows ARM64 release job
requires native hard pinning and a valid process-group snapshot; this does
not require the runner to expose more than one processor group.

On Windows pick the expected native ABI and require `windows-hard-affinity`,
`windows-process-groups`, `windows-cpu-sets`, and `windows-numa-stripes` to
exercise the native APIs. The optional `windows-multi-group-membership`
and `windows-multi-group-primary-mask` requirements specifically need a
process with more than one assigned processor group. The second additionally
requires the OS to supply a scoped mask in the calling thread's primary
group, while the full mask remains unsupported. For tests on multi-node hardware,
`linux-numa-two-node-policy` and `windows-numa-two-preferences` prove that
two nodes were part of the exercised policy/request. The distinct
`linux-numa-observed-two-nodes` and `windows-numa-observed-two-nodes`
options require actual sampled pages on both selected nodes. They report the
outcome of one run, not a portable placement guarantee. An unavailable
capability or an unobserved outcome fails the explicitly requested gate,
but ordinary test runs still report conditional skips instead.
