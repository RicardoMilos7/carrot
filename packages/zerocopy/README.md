# zerocopy

`copy_range` transfers an explicit file range with `copy_file_range` on Linux
and a bounded buffered fallback on other hosts or filesystems. It reports the
exact byte count, whether every byte used the kernel path, and short EOF.
Neither file cursor moves. `copy_range_with_kernel(..., false)` deliberately
exercises the portable path. Open a separate destination without append mode;
a failure can leave a partially written range.

`send_file` streams a range using a `TcpStream`'s normal write/readiness
semantics and a bounded buffer, preserving the file cursor. It reports
`zero_copy: false`. Use `send_file_kernel` to prefer Linux's native sendfile
operation and wait through reactor readiness on a full socket. It protects
the caller from SIGPIPE without changing the process-wide signal disposition.
Native disk access can still block the calling thread: use `send_file` to
keep reads on the standard helper pool. Native macOS/Windows socket transfer,
splice/tee/clone operations from #1353, and benchmarks remain follow-ups.

A temp file fixture and in-process IPv4 loopback cover the offset, EOF,
bounded fallback and cursor guarantees:

    carrot test packages/zerocopy

## Local measurement

`carrot run --release packages/zerocopy/fixtures/loopback_bench.ct` warms both
paths, then alternates six timed 32 MiB loopback transfers. It checks lengths
and boundary bytes of every received chunk before reporting per-run times
in nanoseconds. On the Linux x86-64 cloud container, the medians were 10.80 ms
for sendfile and 25.33 ms for the buffered path (about 2.35× faster). This is
a warm-cache local observation, not a cold-disk or cross-platform guarantee.
