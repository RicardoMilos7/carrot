# Explicit file-range transfers

Stage 3 issue #1353. The current package distinguishes native file-to-file
and socket paths from portable buffered transport.

- **ZC1. Positions and progress.** Offset and length must fit the native
  signed offset domain. Source EOF is a successful short transfer. The
  caller owns both streams, source ranges must not overlap destination ranges
  of the same file, and the destination must not use append mode. The normal
  operation preserves file cursors. Errors may leave partial output.
- **ZC2. File-to-file.** On Linux, request copy_file_range; otherwise use a
  buffer of at most 64 KiB. If the native operation declines partway through,
  the buffered path resumes at the transferred offset rather than replaying
  it. `Transfer.zero_copy` is true only when every transferred byte took
  the native path and at least one byte transferred.
- **ZC3. File-to-socket.** `send_file` is portable and uses the stream's
  readiness behavior. `send_file_kernel` requests Linux sendfile; it
  handles socket backpressure via the reactor and uses the provided deadline
  for native readiness waits. Native source-disk I/O can still block a
  worker. SIGPIPE protection changes the calling thread's mask only and
  preserves preexisting pending signals. Unsupported native transfer uses
  the portable path and its normal stream timeouts.
- **ZC4. Not shipped.** Native macOS/Windows socket transfer, pipes/splice/tee,
  and filesystem clone support remain follow-ups.

Verification: `carrot test packages/zerocopy` and the release variant cover
byte-exact offset copies, forced fallback, EOF, cursor preservation, loopback
transfer, and EPIPE without process termination.
