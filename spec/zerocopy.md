# Explicit file-range transfers

Stage 3 issue #1353. The current package distinguishes native file-to-file
and socket paths from portable buffered transport.

- **ZC1. Positions and progress.** Offset and length must fit the native
  signed offset domain. Source EOF is a successful short transfer. The
  caller owns both streams, source ranges must not overlap destination ranges
  of the same file, and the destination must not use append mode. The normal
  operation preserves file cursors. Errors may leave partial output.
- **ZC2. File-to-file.** On Linux, request copy_file_range. Windows attempts
  FSCTL_DUPLICATE_EXTENTS_TO_FILE for the aligned prefix within the existing
  lengths of both files. A large prefix is split into requests below the
  Windows 4 GiB limit. If a final 4 KiB-aligned extent is rejected, a
  strictly smaller 64 KiB-aligned prefix is tried once when both offsets
  allow it. Other hosts or unsupported requests use a buffer of at most
  64 KiB. If a native request declines or leaves an unaligned
  tail, the buffered path resumes at the confirmed offset rather than
  replaying it. `Transfer.zero_copy` is true only when every transferred byte took
  the native path and at least one byte transferred.
  Linux native requests and the portable file-to-file loop both use
  `File.copy_range_to`: one helper-pool operation in a task, with no
  scheduler round trip per chunk. On Windows, descriptor length checks
  and the extent request run together on a helper without any seeks;
  its fallback uses the same pooled copy. The arbitrary-range operation
  deliberately does not use Apple's [`fcopyfile` data path](https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.c#L2858-L2937),
  which copies through EOF and can truncate the destination, nor Microsoft's
  [`CopyFileExW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-copyfileexw),
  which copies by pathname, has no byte-range parameters, and can copy
  metadata and alternate streams. Neither can replace an exact, data-only
  copy into the caller's already-open destination.
- **ZC3. File-to-socket.** `send_file` prefers native Linux or Darwin
  sendfile, or Windows overlapped TransmitFile. `send_file_kernel` also
  accepts a deadline for socket readiness or completion. Both honor the
  configured per-write timeout independently of the overall wait deadline.
  `send_file_portable` forces bounded reads and writes regardless of native
  capabilities. Windows requests cancellation
  on deadline expiration and drains completion before releasing native state.
  Windows ranges of at most 4 KiB after clamping to EOF use a single bounded
  buffer before any native submission and report `zero_copy: false`. These
  writes respect the remaining caller deadline and the stream's per-write
  timeout without modifying that setting. Larger native requests can pend;
  an operation that has already been submitted is never replayed through
  the buffered path.
  A Linux or Darwin task parks during each bounded sendfile attempt on the
  nonblocking socket. The synchronous helper rejoins before either descriptor
  can be closed and checks the original deadlines at dequeue time, before
  entering the syscall. This is not a hard return deadline: even an expired queued
  attempt must be reaped, and in-flight source-disk I/O cannot be canceled.
  No new syscall starts if the helper finds the deadlines have passed.
  Socket readiness still waits in the calling task, outside the helper.
  Linux SIGPIPE protection preserves preexisting pending signals and
  changes only the syscall thread's mask. Linux switches to buffered
  writes only if the native path is unsupported before any progress.
  Darwin enables the socket's SO_NOSIGPIPE option before dispatch. The
  dynamically loaded function stays live until the helper rejoins; the
  helper captures the thread-local status and confirmed length together.
  Progress reported with Darwin interruption or backpressure advances the
  range; Darwin's unsupported-operation fallback starts at the confirmed
  offset. Any portable fallback uses the remaining
  period from the original request and the configured per-write timeout.
  Zero-copy here refers to avoiding a userspace payload copy, not the
  kernel's internal implementation.
- **ZC4. Whole-file clone.** `clone_file` tries Linux FICLONE when enabled.
  Windows attempts extent cloning for an aligned prefix in a fresh,
  exclusively created destination. It preserves any confirmed clone prefix
  and buffers only the remaining bytes. Unsupported filesystems and other
  hosts use bounded buffered copying.
  The source must be a stable regular file. Only file content is copied.
  The destination is created exclusively, so an existing path is never
  replaced. A failure during copying may leave a partial new file.
  On macOS, `clone_file_allowing_metadata` opts into fclonefileat on an
  opened descriptor verified to be a regular file. The native operation
  does not replace existing entries. It can copy permissions and extended
  attributes but does not request source ownership or ACL preservation.
  Only unsupported-operation and cross-volume errors take the data-only
  fallback; other native errors propagate. `clone_file` on macOS remains
  data-only and intentionally does not choose fclonefileat. It uses
  fcopyfile(COPYFILE_DATA) on the already opened descriptors and reports
  `zero_copy: false`, because libc may copy through user space.
  In a task, the source check/open, optional native clone, exclusive
  destination creation, and portable fallback run together on the
  I/O helper pool.
- **ZC5. Pipes.** Linux owns separate close-on-exec read/write handles.
  Ordinary reads and writes wait through reactor readiness. A closed
  reader produces an error without terminating the process. One-shot
  `splice` transfers between pipes or connects a pipe to a file or TCP
  stream; file variants preserve the explicit cursor. `tee` duplicates
  without consuming the source. These operations can return WouldBlock or
  short progress. File-backed splice runs on a helper in a task, leaving
  pipe readiness and short-progress reporting unchanged. On other targets the
  pipe constructor rejects with Unsupported; no buffered tee can preserve
  its non-consuming semantics.
- **ZC6. Native verification.** The default macOS data-only path is not a
  copy-on-write clone; the opt-in metadata-preserving path can be. Native Windows transport and range calls are
  also checked by the Windows integration runner.

Verification: `carrot test packages/zerocopy` and the release variant cover
byte-exact offset copies, forced fallback, EOF, cursor preservation, loopback
transfer across multiple native submissions (including the 16 MiB Winsock
boundary), EPIPE without process termination, clone independence after a
write to the new file, refusing to replace an existing destination,
pipe duplication and consumption, and a file–pipe–TCP loop through
127.0.0.1. Tests inject native clone errors to exercise real fallback and
the no-replacement policy. macOS tests additionally check a dangling
destination symlink and metadata behavior where the filesystem supports it. A
separate Linux/macOS test fills the sender's small socket buffer and verifies
that the one scheduler worker can run the reader before the send expires.
