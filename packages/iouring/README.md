# iouring

An owned Linux io_uring checkpoint for #1344. It has no liburing dependency
and does not change the standard reactor. It validates the kernel-provided
mapping layout, uses atomic queue indexes, supports batched NOPs (including
links), owned-file or registered-file fsync, completion timeouts, and opcode
probing. A task may wait on the ring or an explicitly registered eventfd
using standard reactor readiness. Registered file tables can be updated while
idle. NOP and fsync never hand the kernel an application-memory pointer.

SQPOLL and raw submission are deliberately absent. File or socket payload I/O,
fixed-buffer registration, cancellation and timeout requests, and benchmarks
remain follow-ups. No unchecked borrowed-memory submission is
provided. Non-Linux hosts return `Unsupported`.

    carrot test packages/iouring -v

The kernel fixture runs when ring creation is allowed. It reports a clear skip
when unavailable or blocked by the container; that is not a successful live
queue-path test.
