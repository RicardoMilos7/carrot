# zerocopy

`copy_range` transfers an explicit file range with `copy_file_range` on Linux
and tries Windows extent cloning for aligned ranges within existing file
lengths. Other hosts and filesystems use the bounded buffered fallback. It reports the
exact byte count, whether every byte used the kernel path, and short EOF.
Neither file cursor moves. `copy_range_with_kernel(..., false)` deliberately
exercises the portable path. Open a separate destination without append mode;
a failure can leave a partially written range.

`send_file` streams a range using a `TcpStream`'s normal write/readiness
semantics and a bounded buffer, preserving the file cursor. It reports
`zero_copy: false`. Use `send_file_kernel` to prefer native sendfile on
Linux or macOS and wait through reactor readiness on a full socket. Windows
uses [Winsock TransmitFile](https://learn.microsoft.com/en-us/windows/win32/api/mswsock/nf-mswsock-transmitfile)
with an explicit offset and a reaped overlapped operation. Ranges of at most
4 KiB after EOF clipping use a bounded buffer and the normal socket write
path. For these small ranges, both the transfer deadline and the stream's
configured write timeout apply. File access is not interrupted but consumes
part of the transfer time available for the writes. Larger transfers use
TransmitFile, which can still pend even with `TF_WRITE_BEHIND`, for example
with an uncached file.
Neither path leaves the CRT file cursor changed. If an outstanding native
operation times out, it is canceled and reaped, and the caller should close
the connection rather than retry: some bytes might already have been sent.
Unsupported providers use the buffered path.
Linux uses a thread-local SIGPIPE mask; macOS ensures the stream has
`SO_NOSIGPIPE` enabled. Partial Darwin progress is counted even when
the syscall reports interruption or backpressure. Here, `zero_copy`
means that payload bytes stayed in kernel space, not a promise that
the kernel performs no internal copies. Native disk access can still
block the caller: use `send_file` to keep reads on the standard helper
pool when choosing the portable path.

`clone_file` creates a fresh destination and attempts Linux copy-on-write
cloning, or Windows extent cloning for aligned whole-file ranges, before
falling back to a bounded buffered copy. On macOS, the default uses [fcopyfile](https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.3)
with data only and reports no zero-copy claim. Unsupported operations use the portable path. It copies contents only, never overwrites an existing
destination, and may leave a partially written new file on error. Use
`clone_file_with_kernel(..., false)` to avoid native filesystem work on the
calling thread.

For macOS, `clone_file_allowing_metadata` opts into copy-on-write
[`fclonefileat`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/man/man2/clonefile.2)
on compatible filesystems. It validates the opened file and asks the kernel
to create the destination without replacing an existing entry. Unlike the
data-only API, this path can carry source permissions, extended attributes,
and other native metadata; it does not request source ownership or ACL
preservation. When cloning is unsupported or the paths span filesystems,
only the file contents are copied. Other native errors are not hidden.

On Linux, `Pipe.new()` creates independent nonblocking read and write handles.
Their standard Read/Write operations use reactor readiness. `splice` moves
data between pipes; `tee` duplicates it without consuming the input.
`splice_from_file` / `splice_to_file` preserve the file cursor, while
`splice_from_socket` / `splice_to_socket` can transfer TCP data without a
userspace buffer. These one-shot calls can return a short count or WouldBlock.
The filesystem side can still block. Unsupported targets return Unsupported;
tee has no buffered fallback because reading would consume the source.

A temp file fixture and in-process IPv4 loopback cover the offset, EOF,
bounded fallback and cursor guarantees. On Linux and macOS, a separate
one-worker test checks that a blocked native send lets its reader run:

    carrot test packages/zerocopy

## Local measurement

`carrot run --release packages/zerocopy/fixtures/loopback_bench.ct` warms both
paths, then alternates six timed 32 MiB loopback transfers. It checks lengths
and boundary bytes of every received chunk before reporting per-run times
in nanoseconds. On the Linux x86-64 cloud container, the medians were 10.80 ms
for sendfile and 25.33 ms for the buffered path (about 2.35× faster). This is
a warm-cache local observation, not a cold-disk or cross-platform guarantee.
