# iouring

An owned Linux io_uring checkpoint for #1344. It has no liburing dependency
and does not change the standard reactor. It validates the kernel-provided
mapping layout, uses atomic queue indexes, supports batched NOPs (including
links), owned-file or registered-file fsync, completion timeouts, and opcode
probing. A task may wait on the ring or an explicitly registered eventfd
using standard reactor readiness. Registered file tables can be updated while
idle. Use `register_empty_files` to reserve a table up front, then
`update_files` to populate individual slots. Vacant slots cannot be used
for I/O. On supporting kernels, `open_path_registered` and
`open_at_registered` open directly into a vacant slot instead of allocating
a process descriptor. A successful completion reports zero with no
`Completion.file`; use the slot you supplied for subsequent I/O.
NOP and fsync never hand the kernel an application-memory pointer.

Non-Linux hosts return `Unsupported`. The benchmark below needs a native
Linux ring; it exits with an explicit skip if setup is denied.

    python3 tests/check_iouring.py --carrot target/ci/carrot

The kernel fixture runs when ring creation is allowed. It reports a clear skip
when unavailable or blocked by the container; that is not a successful live
queue-path test.

Use `poll_socket` or `poll_file` to queue one readiness notification.
The ring owns a close-on-exec duplicate until completion, independently
of the original handle. `cancel(cancellation_key, target_key)` stages
a separate operation; collect both completions before reusing the target
key. A cancellation can lose a race to completion, and one completion
slot stays available for cancellation when ordinary work fills the ring.
`drained_nop` provides a fence behind existing requests. `Ring.with`
can opt into single-issuer setup on supported kernels; all submissions
must then stay on the native thread that created the ring.

The native polling and cancellation tests skip with an explicit reason
when the kernel or sandbox denies io_uring. Separate anonymous-mapping
fixtures verify the slot reservation, descriptor ownership, and
retention of a cancelled key until its cancellation completion.


Use `read_at`, `read_into_at` and `write_at` for explicitly positioned file
operations with owned buffers. A request can submit up to 1 MiB and the
ring holds up to 16 MiB of payload capacity across requests. A read returns
the verified prefix, and a write returns its original buffer. The original
file handle returns with the completion. Dropping the ring discards
unpublished work without submitting it, and cancels/drains submitted
requests before freeing user buffers. This can block during teardown.
If the kernel prevents teardown from confirming the remaining ownership,
the process aborts instead of freeing memory the kernel could still use.
Compile-fail fixtures reject borrowed buffers and use after transfer.

Use `readv_at` and `writev_at` to submit up to 64 owned segments in a
single positioned request. The aggregate length still cannot exceed 1 MiB.
`Completion.buffers` returns the segments in order; a short read empties
unused segments while retaining their allocations. The ring accounts
for both payload capacity and vector tables against its 16 MiB budget.


For repeatedly used file buffers, `register_buffers` transfers an owned
table of initialized buffers to Linux. `read_fixed_at` and `write_fixed_at`
use a slot without relocating it, and `visit_registered_buffer` gives a
scoped view without copying. A slot stays inaccessible until its matching
completion is read. The kernel's pinning and memlock policies still
apply. Use `unregister_buffers` on an idle ring to get the table back.


`send`, `recv` and `recv_into` take ownership of a TCP stream while work is
pending and return it through completion with its buffer. Sends suppress
SIGPIPE and report short progress; receives return only the received
prefix. `sendmsg` and `recvmsg` do the same across up to 64 owned segments
with no ancillary data; the native message header, vector table, and
buffers stay alive until the operation completes. A submitted
`timeout` or `link_timeout` has its own completion
and retains its timer storage until the kernel is finished. These differ
from a deadline on `wait_timeout`, which does not submit a timer.

`accept_tcp` takes an owned listener and returns it on completion, with
a nonblocking, close-on-exec stream on success. Use the stream in the
completion rather than treating the numeric result as another owner.
Dropping a ring before collecting a successful accept closes that newly
accepted connection. The loopback ownership tests also run on hosts
that restrict `io_uring_setup`; the live queue fixture reports a skip
in that case.

Use `connect_tcp` with a numeric IPv4 `net.SocketAddr`, or
`connect_tcp_v6` with a numeric IPv6 address, port and optional scope ID,
to queue a Linux connection. The ring owns the socket and its endpoint bytes. A successful
completion returns the stream, and an error, cancellation or drop closes it.
The synchronous loopback fixture exercises the same socket address before
simulating the completion when the host blocks the native ring.

`open_path` and `open_at` queue OPENAT with an owned path string. On
success, take the file from the completion, not the numeric descriptor.
`open_at` owns a duplicate of the starting directory descriptor, but
does not confine traversal to that directory. `OpenMode.CreateNew`
makes a read/write owner-only file and never truncates an existing path.
NUL-containing, empty and oversized paths are rejected before submission.

`stat_path` and `stat_at` queue STATX and return metadata in
`Completion.stat`. Missing fields are `None` according to the kernel
result mask. Set `follow_symlinks` to false for information on the final
symbolic link rather than its target.

`close_registered` queues a direct CLOSE for one registered file slot
when earlier non-CLOSE operations have finished. It leaves the original process descriptor
open and the slot vacant until `update_files` replaces its entry. Direct
CLOSE requires a kernel with slot support. For unregistered files, use
`File.close()` after the preceding request returns the file.

The unsafe `submit_raw` escape hatch stages one ordinary 64-byte
`Sqe` with exactly one CQE. The caller must keep external resources live
and satisfy the UAPI operation's invariants. Buffer selection and skipped
CQEs are rejected; use the typed operations for owned descriptors or
buffers that need safe automatic cleanup.

SQPOLL is opt-in through `RingOptions.sq_poll_idle_ms` and requires
Linux support for nonregistered descriptors in SQPOLL. It creates a
kernel submission thread that can stay active for the configured idle
interval. The ring publishes entries only on submit, and wakes a sleeping
kernel thread when needed. Its return count is newly published requests,
not operations already consumed by the kernel. A submission slot
stays available for cancellation even before the poll thread advances.

### Read benchmark

Run `carrot run --offline --release benches/iouring/read.ct` from the repo
root. It warms a temporary file, compares offset reads through `std.fs` with
batches of 16 owned reads, and reports seven-sample medians for the same
4 MiB per sample. Both paths reuse open descriptors and verify completion
sizes and block boundaries. The development container denied ring setup.
In the [Linux CI run](https://github.com/RicardoMilos7/carrot/actions/runs/50723658216/job/156521450788),
the benchmark measured 0.466 ms for sequential reads and 0.638 ms for the
ring batch. For this warm-cache workload, batching did not improve latency.
