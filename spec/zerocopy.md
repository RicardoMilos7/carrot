# Explicit file-range transfers

Stage 3 issue #1353. The current package distinguishes native file-to-file
and socket paths from portable buffered transport.

- **ZC1. Positions and progress.** Offset and length must fit the native
  signed offset domain. Source EOF is a successful short transfer. The
  caller owns both streams, source ranges must not overlap destination ranges
  of the same file, and the destination must not use append mode. The normal
  operation preserves file cursors. Errors may leave partial output.
- **ZC2. File-to-file.** On Linux, request copy_file_range. Windows attempts
  FSCTL_DUPLICATE_EXTENTS_TO_FILE for aligned ranges within the existing
  lengths of both files. Other hosts or unsupported requests use a buffer
  of at most 64 KiB. If the native operation declines partway through,
  the buffered path resumes at the transferred offset rather than replaying
  it. `Transfer.zero_copy` is true only when every transferred byte took
  the native path and at least one byte transferred.
  Linux native requests and the portable file-to-file loop both use
  `File.copy_range_to`: one helper-pool operation in a task, with no
  scheduler round trip per chunk. Windows extent cloning keeps its
  own blocking call; its fallback uses the same pooled copy.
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
  Progress reported with Darwin interruption or backpressure advances the
  range before retrying. Native source-disk I/O can still block a worker.
  Linux SIGPIPE protection preserves preexisting pending signals and
  changes only the calling thread's mask. Darwin enables the socket's
  SO_NOSIGPIPE option. If native transfer is unsupported, the portable
  fallback resumes after any confirmed progress and uses the time left in
  the original request, in addition to the configured per-write timeout. Zero-copy here refers to avoiding a
  userspace payload copy, not the kernel's internal implementation.
- **ZC4. Whole-file clone.** `clone_file` tries Linux FICLONE when enabled.
  Windows attempts extent cloning for an aligned whole-file range in a
  fresh, exclusively created destination. Unsupported filesystems and
  other hosts use bounded buffered copying.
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
- **ZC5. Pipes.** Linux owns separate close-on-exec read/write handles.
  Ordinary reads and writes wait through reactor readiness. A closed
  reader produces an error without terminating the process. One-shot
  `splice` transfers between pipes or connects a pipe to a file or TCP
  stream; file variants preserve the explicit cursor. `tee` duplicates
  without consuming the source. These operations can return WouldBlock or
  short progress. Filesystem work can still block. On other targets the
  pipe constructor rejects with Unsupported; no buffered tee can preserve
  its non-consuming semantics.
- **ZC6. Native verification.** The default macOS data-only path is not a
  copy-on-write clone; the opt-in metadata-preserving path can be. Native Windows transport and range calls are
  also checked by the Windows integration runner. Native cloning and native file-to-socket and pipe disk
  I/O do not share the bounded file-to-file helper operation.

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
