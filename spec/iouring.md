# Linux io_uring checkpoints

Stage 3 issue #1344. This package does not change the standard reactor or
select it as the I/O backend.

- **UR1. Setup.** Linux uses the kernel's setup, enter and register syscalls
  and kernel-owned shared mappings. Size and mapping offsets are bounded and
  validated. Queue indexes use atomic accesses. Non-Linux hosts are
  unsupported; a kernel policy denial is distinguished from a bad layout.
  Setup requires the Linux 5.6 kernel capability baseline (or equivalently
  backported support), and records its supported-opcode map once.
  `RingOptions` can select an explicit CQ size and single-issuer setup.
  Single-issuer submissions must remain on the ring's original native
  thread and require kernel support.
- **UR2. Batching.** Stage NOPs (including links) and fsync of a moved, owned
  file. Unpublished entries are not visible to Linux. An explicit submission
  publishes and consumes as many entries as the kernel reports. Duplicate
  outstanding user IDs and queue overflow are rejected. Completion returns
  the file after the kernel no longer needs it. A caller may mark its
  last private typed request for linking or draining, without ever
  writing the fields of a published entry.
- **UR3. Waiting.** Pop is nonblocking. Tasks and outside threads can wait on
  completion-descriptor readiness through the standard reactor with an
  optional timeout. An owned nonblocking eventfd can provide a separate
  readiness source; the ring can return to built-in readiness by unregistering
  the eventfd when idle. Before parking after clearing the event counter, the
  consumer rechecks the completion ring. Timeout does not cancel the
  underlying request. Probe reports bounded kernel opcode capabilities.
- **UR4. Lifetime.** The ring owns the descriptor and mappings. No staged
  addressless operation supplies a user-memory pointer. Positional file
  requests transfer their file and buffer into the ring; borrowing a
  caller's buffer is forbidden. Reads expose only the verified length and
  writes return the original buffer. Positional vectored requests accept
  1–64 nonempty segments and keep both the segment owners and the native
  vector table alive through completion. Vectored reads expose only the
  confirmed aggregate prefix across those same segments; vectored writes
  return the original segments intact. No request may exceed 1 MiB of
  payload and the ring owns at most 16 MiB of payload capacity at once
  (including the capacity of vectored request tables).
  Drop discards unsubmitted work and cancels/drains submitted work
  before freeing user-memory buffers. It cannot safely return if the
  kernel refuses to confirm completion, and then aborts instead.
  SQPOLL cannot consume entries past the published tail, so unpublished
  entries are discarded the same way even with its polling thread active.
- **UR5. Fixed files.** The kernel takes references to registered descriptors.
  Existing callers retain the original File values. Updating or unregistering
  a file table requires no outstanding operations. Reserved sparse slots
  remain vacant until an update fills them. Fixed-file fsync and
  positioned plain, vectored and registered-buffer I/O name a table index,
  never a process descriptor. Completions return the operation buffers,
  not a second file owner.
- **UR6. Addressless operations.** A drained NOP orders completion after
  earlier requests. Single-shot file and TCP readiness waits own duplicated
  descriptors until completion. A registered poll instead uses the table's
  reference, with no descriptor duplicate. Cancellation targets a pending request by
  key; its own completion is independent and can report that the target
  already finished. A target key is reserved until both results are read.
  One CQ slot is reserved for cancellation even at normal queue capacity.
- **UR7. Registered buffers.** The ring owns and registers a bounded,
  initialized buffer table while idle. The same payload memory budget
  includes the table. Fixed reads and writes explicitly name a slot,
  disallow another operation on that slot, and return its index with
  the completion. Callers cannot inspect or refill a slot before its
  completion is popped. An idle ring can unregister and return the table.
  Drop drains operations using fixed buffers before the table is unpinned.
  Kernel memory-lock limits and permission failures are explicit.
- **UR8. TCP and kernel timeouts.** Single-shot send/receive requests
  own their stream and buffer until completion. Sends use MSG_NOSIGNAL
  and can report short progress; receive exposes only bytes read.
  SENDMSG and RECVMSG use the same owned vector limits and keep the
  header and segments alive, but do not expose ancillary data. A
  single-shot accept owns its listener and returns it regardless of outcome,
  together with a nonblocking, close-on-exec stream on success. The numeric
  result does not convey ownership. Drop drains published accepts and closes
  any unclaimed stream. A numeric IPv4 or IPv6 TCP connect owns its
  socket and native endpoint until completion, closing the socket on failure and returning
  a nonblocking, close-on-exec stream only on success. A
  relative kernel timeout and a timer linked to the preceding private
  SQE both own their timespec through completion or drain. Failed link
  staging leaves the previous request unchanged. A kernel timeout CQE
  is separate from the caller's reactor wait deadline.
- **UR9. Path opens.** OPENAT copies a nonempty, NUL-free path into the
  request and retains a close-on-exec copy of any starting directory
  descriptor. The returned descriptor always transfers to an owned std
  File on success, including teardown when not collected by the caller.
  Exclusive create never truncates and limits the initial mode to owner
  read/write. Directory-relative resolution is not path confinement.
  A direct open instead reserves a vacant registered slot, fills it on a
  successful CQE, and leaves it vacant on failure. The completion contains
  no process descriptor. Already occupied or reserved slots are rejected.
- **UR10. Metadata.** STATX owns the same path and directory resources
  and a full kernel-layout output buffer until its CQE. A request can
  choose not to follow a final symbolic link. Metadata exposes fields
  selected by the kernel's returned mask and preserves full signed Unix
  seconds with validated fractional nanoseconds.
- **UR11. Direct close.** CLOSE of a registered file slot asks the kernel
  to release its reference without closing the caller's original descriptor.
  Earlier non-CLOSE work must be completed before staging direct CLOSE. The slot cannot be reused until its CQE, and a vacant slot
  needs a successful registration update before other requests can use it.
- **UR12. Raw entries.** Unsafe submission uses the same key and queue
  capacity rules and drains one completion per entry. External pointers
  or resources remain the caller's responsibility. Multishot and
  auxiliary CQEs, register/map mutation and completion suppression do
  not satisfy its safety contract.
- **UR13. SQPOLL.** An opt-in idle interval starts a Linux polling thread
  only when nonregistered descriptors are supported. Submit publishes
  the tail, issues the required memory barrier, and wakes a sleeping
  thread if requested by the kernel. SQPOLL reports newly published
  entries instead of the count synchronously consumed. SQPOLL reserves
  a submission slot so cancellation does not require the polling thread
  to have advanced the head yet.

Verification: `carrot test packages/iouring -v` checks the open and bounds
paths, plus simulated SQ/CQ reservations, kernel field encodings, and
descriptor ownership. On an allowed kernel it exercises NOP links, fsync,
readiness, cancellation, owned read/write, native TCP, and dropping with
in-flight user memory. A real Linux loopback `accept4` descriptor also tests
transfer and teardown through a simulated ring on restricted hosts. The
vectored fixture tests the same native vector addresses with Linux
`preadv`/`pwritev` before simulating their CQEs on these hosts. A
seccomp/kernel-policy skip does not verify the live queue path.
`tests/s3_iouring` checks compile-time rejection of borrowed buffers and use
after moving a buffer into a request.
