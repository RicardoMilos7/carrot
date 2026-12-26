// A member that no program here reaches, so the host function it needs is never asked for (WB9).
__attribute__((import_module("wasi_snapshot_preview1"), import_name("fd_write"))) int fd_write(int, void *, int, int *);
int log_to_a_file(void) { return fd_write(1, 0, 0, 0); }
