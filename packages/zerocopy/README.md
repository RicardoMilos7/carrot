# zerocopy

`copy_range` transfers an explicit file range with `copy_file_range` on Linux
and a bounded buffered fallback on other hosts or filesystems. It reports the
exact byte count, whether every byte used the kernel path, and short EOF.
Neither file cursor moves. `copy_range_with_kernel(..., false)` deliberately
exercises the portable path. Open a separate destination without append mode;
a failure can leave a partially written range.

`send_file` streams a range using a `TcpStream`'s normal write/readiness
semantics and a bounded buffer, preserving the file cursor. It reports
`zero_copy: false`. Native file-to-socket and splice/tee/clone operations from
#1353 remain outside this checkpoint.

A temp file fixture and in-process IPv4 loopback cover the offset, EOF,
bounded fallback and cursor guarantees:

    carrot test packages/zerocopy
