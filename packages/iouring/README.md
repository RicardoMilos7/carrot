# iouring

An owned Linux io_uring checkpoint for #1344. It has no liburing dependency
and does not change the standard reactor. It validates the kernel-provided
mapping layout, uses atomic queue indexes, supports batched NOPs (including
links), owned-file or registered-file fsync, completion timeouts, and opcode
probing. A task may wait on the ring or an explicitly registered eventfd
using standard reactor readiness. Registered file tables can be updated while
idle. NOP and fsync never hand the kernel an application-memory pointer.

SQPOLL and raw submission are deliberately absent. File or socket payload I/O,
fixed-buffer registration, kernel timeout requests, and benchmarks
remain follow-ups. No unchecked borrowed-memory submission is
provided. Non-Linux hosts return `Unsupported`.

    carrot test packages/iouring -v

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
