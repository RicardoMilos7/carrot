# zerocopy

`copy_range` transfers an explicit file range with `copy_file_range` on Linux
and tries [Windows extent cloning](https://learn.microsoft.com/en-us/windows/win32/fileio/block-cloning)
for aligned prefixes within existing file lengths, splitting large requests
below the 4 GiB limit. When a final request is rejected on a 64 KiB
boundary, a smaller whole-cluster prefix may still clone. A declined request
or a short unaligned tail uses the bounded buffered fallback starting after
the confirmed native prefix. It
reports the exact byte count, whether every byte used the kernel path, and
short EOF.
Neither file cursor moves. `copy_range_with_kernel(..., false)` deliberately
exercises the portable path. Open a separate destination without append mode;
a failure can leave a partially written range.
Linux native range copying and the buffered file-to-file fallback use a
single helper submission in tasks, rather than one per 64 KiB read and write.
On Windows the length checks and extent request also run together on a
helper and do not seek. macOS uses the portable path for arbitrary ranges:
[`fcopyfile`](https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.c#L2858-L2937)
copies through EOF and can truncate the destination. Windows
[`CopyFileExW`](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-copyfileexw)
copies by pathname and may copy metadata and alternate streams. Neither
preserves the contract of an exact change to an already-open file.

`send_file` preserves the file cursor and prefers native sendfile on Linux
and macOS. Windows uses [Winsock TransmitFile](https://learn.microsoft.com/en-us/windows/win32/api/mswsock/nf-mswsock-transmitfile)
with an explicit offset and a reaped overlapped operation. Use
`send_file_kernel` to add a deadline to the transfer's waits, or
`send_file_portable` to force the bounded buffered route and keep file reads
on the helper pool. On Linux and macOS, each native attempt in a task also
runs on a helper; the calling task still waits for socket readiness
through the reactor. The original deadlines include the helper queue wait.
An already-running syscall must finish even if disk I/O runs past a
deadline.

Both native and buffered routes honor the stream's configured write
timeout. Windows ranges of at most 4 KiB after EOF clipping and unsupported
providers use bounded buffered writes. For larger transfers, TransmitFile
can pend even with `TF_WRITE_BEHIND`, for example with an uncached file.
If an outstanding native operation times out, it is canceled and reaped.
Close that connection rather than retrying: some bytes might have been sent.

Linux masks SIGPIPE on the thread making the syscall. If Linux reports an
unsupported operation after any native progress, the error is propagated
instead of switching transports. On macOS, the socket has `SO_NOSIGPIPE`
enabled and partial progress is counted even when the syscall reports
interruption or backpressure. Here, `zero_copy` means that
payload bytes stayed in kernel space, not a promise that the kernel
performs no internal copies.

`clone_file` creates a fresh destination and attempts Linux copy-on-write
cloning, or Windows extent cloning for an aligned prefix. Windows buffers
only the tail after a confirmed extent clone. If cloning is unsupported,
the operation uses a bounded buffered copy. On macOS, the default uses [fcopyfile](https://github.com/apple-oss-distributions/copyfile/blob/main/copyfile.3)
with data only and reports no zero-copy claim. Unsupported operations use the portable path. It copies contents only, never overwrites an existing
destination, and may leave a partially written new file on error. In a
task, the clone and any portable fallback run together on an I/O helper.
Use `clone_file_with_kernel(..., false)` to force the portable path.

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
The filesystem side runs on the helper pool in a task. Unsupported targets return Unsupported;
tee has no buffered fallback because reading would consume the source.

A temp file fixture and in-process IPv4 loopback cover the offset, EOF,
bounded fallback and cursor guarantees. On Linux and macOS, a separate
one-worker test checks that a blocked native send lets its reader run.
A simulated disk stall verifies that another task can run while the helper
is blocked and that the caller receives the original Darwin partial status:

    carrot test packages/zerocopy

## Local measurement

`carrot run --release benches/zerocopy/send_file.ct` warms both
paths, then alternates six timed 32 MiB loopback transfers. It checks lengths
and boundary bytes of every received chunk before reporting per-run times
in nanoseconds. On the Linux x86-64 cloud container, the medians were 10.80 ms
for sendfile and 25.33 ms for the buffered path (about 2.35× faster). This is
a warm-cache local observation, not a cold-disk or cross-platform guarantee.
