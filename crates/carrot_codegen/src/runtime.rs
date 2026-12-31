//! The runtime, generated as LLVM IR into every program: the process entry point (`main`), output, `String`
//! allocation and conversions, `Heap` allocation, and the panic path. It calls libc directly: `write`, `malloc`,
//! `realloc`, `free`, and `abort`, and on Windows the CRT's `_write`, `_setmode`, and `_set_abort_behavior`.
//!
//! **Output.** Standard output is block buffered in a 64 KiB buffer (`carrot_rt_out_write`), and flushed through the
//! last newline of a write when fd 1 is a terminal (line buffering, `isatty`). A write at least as large as the buffer
//! goes to the system directly, after what is buffered. Standard error stays unbuffered. The
//! buffer is flushed by `carrot_rt_flush`, which is registered with `atexit`, called by `process.exit` through it,
//! and called by the panic path, the stack-overflow handler, and `carrot_rt_die` before the process ends. The
//! `stdout`/`stderr` handles of `std/io.ct` call `carrot_rt_print` too, so they share these rules.
//!
//! **Input.** Standard input is block buffered in a 4 KiB buffer (`carrot_rt_in_fill`). `carrot_rt_in_read_line`
//! and `carrot_rt_in_read_to_string` consume it, so a line longer than one block and a block that holds more than
//! the caller asked for are both handled. `carrot_rt_is_terminal` answers `isatty` for the stream handles.
//!
//! **Panics.** A panic prints `path:LINE:COL: panic: message` and then a symbolized `stack backtrace:` section, so
//! the message line keeps its stage 0 format. Every panic path first calls `carrot_panic_begin`, the stable,
//! externally visible breakpoint symbol (`spec/debug.md`, DBG1), with the stack still intact. The runtime frames
//! above the panicking function are skipped. On Unix the trace uses libc's `backtrace`/`backtrace_symbols_fd` and
//! needs the `.eh_frame` unwind tables the code generator adds to every function; on Windows it uses
//! `RtlCaptureStackBackTrace`. When the program was built with `-g`, the code generator also defines
//! `carrot_rt_frame_info` over a table of one entry per emitted function (`spec/debug.md`, DBG2), and the backtrace
//! prints `  #N  at <file>:<line> in <Carrot path>` for every frame the table names and `  #N  0x<address>` for the
//! rest; without it the frames print as `backtrace_symbols_fd` does on Unix and as addresses on Windows.
//!
//! **Stack overflow.** The main thread gets an alternate signal stack and a `SIGSEGV` handler on Unix (an
//! `AddVectoredExceptionHandler` filter for `EXCEPTION_STACK_OVERFLOW` on Windows, with a 64 KiB stack guarantee so
//! the filter always has room to flush and report), so a deep recursion ends with `panic: stack overflow` instead
//! of a raw fault.
//!
//! The functions are internal to the module and keep the names they had as C functions (`carrot_rt_*`).

mod windows_args;

use crate::emit::{GenResult, llvm_err};
use crate::platform::{self, SysLayout};
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::types::{BasicMetadataTypeEnum, FunctionType, IntType, PointerType, StructType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::{AddressSpace, AtomicOrdering, IntPredicate};

/// The standard-output buffer size. A terminal is line buffered, so the size only matters for pipes and files,
/// where larger writes are what make printing a lot of output cheap: a small write to a Windows pipe waits for the
/// reader (issue #2087).
const OUT_BUF: u32 = 64 * 1024;
/// The standard-input buffer size. Reads take whole blocks, so a program that reads line by line does not call
/// the operating system once per line.
const IN_BUF: u32 = 4096;
/// The number of frames a panic backtrace captures.
const BACKTRACE_FRAMES: u32 = 64;
/// How long a calibration batch must run before its timing decides the iterations per sample (`define_bench_main`):
/// a millisecond is far above the clock's granularity, so a fast bench is not estimated as one clock tick per call.
const CALIBRATION_NS: u64 = 1_000_000;
/// The calibration batch stops growing here; a bench whose batch never reaches [`CALIBRATION_NS`] measures one
/// iteration per sample instead of looping forever.
const BATCH_MAX: u64 = 1 << 30;
/// The size of the alternate signal stack, so a `SIGSEGV` handler still runs after the main stack is gone.
const ALT_STACK: u32 = 64 * 1024;
/// The stack guarantee the Windows guard reserves, so the vectored filter still has room after the main stack is
/// gone. The system's default leaves only a few kilobytes once the exception dispatcher has run, which is marginal
/// for the flush and the write; the handler could fault and end the process without its message.
const STACK_GUARANTEE: u32 = 64 * 1024;
/// The checking allocator's header: `{ next, size, site, site_len, magic }`.
const HEADER: u64 = 48;
/// The magic word that marks a live checking-allocator block.
const MAGIC: u64 = 0x4255_5244_4e41_4c4c;
/// The magic word of a block that was taken off the live list on purpose (`untrack`): it is still freed normally, but
/// a leak report does not mention it.
const UNTRACKED_MAGIC: u64 = MAGIC + 1;

/// The Windows `WIN32_FIND_DATAW` layout: `dwFileAttributes` first and `cFileName` after the fixed fields.
const FIND_DATA_FILE_NAME_OFFSET: u64 = 44;
/// `sockaddr_in` is 16 bytes on every supported platform. The address bytes start at offset 4; the family's
/// offset differs because Darwin's structure begins with `sin_len`.
const SOCKADDR_PORT_OFFSET: u64 = 2;
const SOCKADDR_ADDR_OFFSET: u64 = 4;
const SOCKADDR_SIZE: u64 = 16;
const SOCKADDR_V6_SIZE: u64 = 28;
const SOCKADDR_STORAGE_BYTES: u64 = 32; // std.net keeps the returned socklen in byte 31
/// `addrinfo.ai_flags`, at the start of the structure on both platforms.
const ADDRINFO_FLAGS_OFFSET: u64 = 0;
/// `AI_PASSIVE`: resolve a wildcard address for `bind`.
const AI_PASSIVE: i32 = 1;
const AF_INET: i32 = 2;
const SOCK_STREAM: i32 = 1;
const SOCK_DGRAM: i32 = 2;
const IPPROTO_TCP: i32 = 6;
/// `SO_NOSIGPIPE`, the macOS socket option that does what `MSG_NOSIGNAL` does for one socket. The value is defined
/// everywhere so the same function body can name it; only macOS sets it.
const SO_NOSIGPIPE_OPTION: i32 = 0x1022;
/// `ioctlsocket`'s "set non-blocking" request. Only Windows uses it; the value is defined everywhere so the
/// same function body can name it.
const FIONBIO: i32 = 0x8004_667e_u32 as i32;
/// `WIN32_FIND_DATAW` is 592 bytes with its 4-byte alignment.
const FIND_DATA_WORDS: u32 = 74;
/// The most bytes `cFileName` can take in UTF-8, with its NUL: 259 code units of three bytes each, and one.
const FIND_NAME_BYTES: u32 = 778;
/// `FILE_ATTRIBUTE_REPARSE_POINT`, the bit that marks a link or junction on Windows.
const FILE_ATTRIBUTE_REPARSE_POINT: u64 = 0x400;
/// `FILE_ATTRIBUTE_DIRECTORY`, the bit that marks a directory in `WIN32_FIND_DATAW.dwFileAttributes`.
const FILE_ATTRIBUTE_DIRECTORY: u64 = 0x10;
/// The `d_type` values of `struct dirent`, the same on Linux and macOS.
const DT_UNKNOWN: u64 = 0;
const DT_DIR: u64 = 4;
const DT_REG: u64 = 8;
const DT_LNK: u64 = 10;
/// The kind codes `dir_next` reports: `metadata`'s kind flags, plus "another kind" and "the listing did not say".
const KIND_FILE: u64 = 1;
const KIND_DIR: u64 = 2;
const KIND_LINK: u64 = 4;
const KIND_OTHER: u64 = 8;
const KIND_UNKNOWN: u64 = 16;
/// `INVALID_FILE_ATTRIBUTES`, what `GetFileAttributesW` returns on failure.
const INVALID_FILE_ATTRIBUTES: u64 = 0xFFFF_FFFF;
/// `MOVEFILE_REPLACE_EXISTING`: `MoveFileExW` replaces an existing destination, as POSIX `rename` does.
const MOVEFILE_REPLACE_EXISTING: u64 = 1;
/// `ERROR_GEN_FAILURE`: what the runtime reports when a failing Windows call sets neither `_doserrno` nor
/// `GetLastError`.
const ERROR_GEN_FAILURE: u32 = 31;
/// `ERROR_NO_MORE_FILES`: `FindNextFileW`'s normal end of a listing, not a failure.
const ERROR_NO_MORE_FILES: u32 = 18;
/// `ERROR_INVALID_NAME`: what `canonicalize` reports on Windows for a path that is not valid UTF-8.
const ERROR_INVALID_NAME: u32 = 123;
/// A Win32 allocation failure, distinct from an invalid path.
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
/// A path byte length cannot be represented by MultiByteToWideChar's signed length.
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
/// `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`: opening a path to resolve it never blocks others.
const FILE_SHARE_ALL: u64 = 7;
/// `OPEN_EXISTING`, `CreateFileW`'s disposition that never creates a file.
const OPEN_EXISTING: u64 = 3;
/// `FILE_FLAG_BACKUP_SEMANTICS`, which lets `CreateFileW` open a directory.
const FILE_FLAG_BACKUP_SEMANTICS: u64 = 0x0200_0000;
/// A path with this many UTF-16 units needs the `\\?\` form: `MAX_PATH` is 260 with the NUL, and `CreateDirectoryW`
/// keeps 12 of them for a file name.
const LONG_PATH_UNITS: u64 = 248;
/// The units of `\\?\UNC\`, the longest prefix a long path gets.
const LONG_PREFIX_UNITS: u64 = 8;
/// The UTF-16 buffer `GetFinalPathNameByHandleW` fills: the longest path Windows has, in code units.
const FINAL_PATH_UNITS: u64 = 32768;
/// The `S_IFMT` mask and the file, directory, and link kinds it selects (`_S_IFMT` and the `_S_IF*` values on
/// Windows agree with the POSIX ones for these three kinds).
const S_IFMT: u64 = 0o170000;
const S_IFREG: u64 = 0o100000;
const S_IFDIR: u64 = 0o040000;
const S_IFLNK: u64 = 0o120000;

/// The `open` flags a file handle uses. Linux, macOS, and the Windows CRT disagree on every value except the
/// access mode, so the runtime picks the set for the system it generates for. `binary` is `O_BINARY` on Windows
/// (a file is opened without newline translation) and zero elsewhere, where there is no such flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OpenFlagConstants {
    read_only: u32,
    write_only: u32,
    read_write: u32,
    append: u32,
    truncate: u32,
    create: u32,
    exclusive: u32,
    binary: u32,
}

fn open_flag_constants(windows: bool, darwin: bool) -> OpenFlagConstants {
    if windows {
        OpenFlagConstants {
            read_only: 0x0000,
            write_only: 0x0001,
            read_write: 0x0002,
            append: 0x0008,
            truncate: 0x0200,
            create: 0x0100,
            exclusive: 0x0400,
            binary: 0x8000,
        }
    } else if darwin {
        OpenFlagConstants {
            read_only: 0,
            write_only: 1,
            read_write: 2,
            append: 0x0008,
            truncate: 0x0400,
            create: 0x0200,
            exclusive: 0x0800,
            binary: 0,
        }
    } else {
        OpenFlagConstants {
            read_only: 0,
            write_only: 1,
            read_write: 2,
            append: 0o2000,
            truncate: 0o1000,
            create: 0o100,
            exclusive: 0o200,
            binary: 0,
        }
    }
}

/// The mode `open` gives a file it creates: the usual 0666 (the umask applies), or the CRT's two permission bits
/// on Windows, where every other bit is ignored.
fn open_create_mode(windows: bool) -> u64 {
    if windows { 0o600 } else { 0o666 }
}

/// The runtime functions the generated code calls.
pub(crate) struct Runtime<'ctx> {
    /// `(fd: i32, ptr, len: usize, newline: i32)`
    pub print: FunctionValue<'ctx>,
    /// Checked byte output: the accepted prefix, or a negative OS error.
    pub stream_write: FunctionValue<'ctx>,
    /// Checked stdout flush: zero, or a positive OS error.
    pub flush: FunctionValue<'ctx>,
    /// `(fd: i32) -> i1`: whether the descriptor is a terminal.
    pub is_terminal: FunctionValue<'ctx>,
    /// `(out: *String, err: *i32) -> i32`: reads one line of standard input; 0 is a line (or the last one), 1
    /// is the end of input with nothing read, and -1 is an error, whose OS code is stored in `err`.
    pub in_read_line: FunctionValue<'ctx>,
    /// `(out: *String, err: *i32) -> i32`: reads the rest of standard input; 0 is success and -1 an error,
    /// whose OS code is stored in `err`.
    pub in_read_to_string: FunctionValue<'ctx>,
    /// `(out: *List<u8>, max: usize) -> isize`: appends up to `max` buffered standard-input bytes to `out` in one
    /// copy, reading a block when none are buffered; 0 is the end of the input and -1 a read error, whose OS code
    /// `in_error` then reports.
    pub in_read: FunctionValue<'ctx>,
    /// `(delim: i8, out: *List<u8>) -> isize`: appends standard input to `out` up to and including the first
    /// `delim`, or to the end of the input, a block at a time; the count, or -1 on a read error (`in_error`).
    pub in_read_until: FunctionValue<'ctx>,
    /// `() -> i32`: the OS code of the last standard-input read error.
    pub in_error: FunctionValue<'ctx>,
    /// `(msg, msg_len: usize, file, file_len: usize, line: i32, col: i32)`, never returns.
    pub panic: FunctionValue<'ctx>,
    /// `(msg, msg_len: usize, snip, snip_len: usize, file, file_len: usize, line: i32, col: i32)`, never returns.
    pub panic_ctx: FunctionValue<'ctx>,
    /// `(prefix, prefix_len, extra, extra_len, file, file_len, line, col)`, never returns.
    #[allow(dead_code)]
    pub panic_with_str: FunctionValue<'ctx>,
    /// `(prefix, prefix_len, val: i64, signed: i1, file, file_len, line, col)`, never returns.
    #[allow(dead_code)]
    pub panic_with_int: FunctionValue<'ctx>,
    /// `(verb, verb_len, lhs: i64, rhs: i64, signed: i1, binary: i1, file, file_len, line, col)`, never returns.
    pub panic_overflow: FunctionValue<'ctx>,
    /// `(index: i64, len: i64, file, file_len: usize, line: i32, col: i32)`, never returns.
    pub panic_bounds: FunctionValue<'ctx>,
    /// `(ptr, cap: usize)`
    pub string_free: FunctionValue<'ctx>,
    /// `(out: *String)`: an empty `String`.
    pub string_new: FunctionValue<'ctx>,
    /// `(dst: *String, src: *String)`: a copy of `src`'s buffer.
    pub string_clone: FunctionValue<'ctx>,
    /// `(s: *String, ptr, len: usize)`: appends `len` bytes, growing the buffer when needed.
    pub string_push_str: FunctionValue<'ctx>,
    /// `(size: usize, site, site_len: usize)`: an allocation of at least one byte that panics on failure. In a
    /// test build it is the checking allocator, which records the source location for a leak report.
    pub alloc: FunctionValue<'ctx>,
    /// `(ptr)`: frees an allocation made by `alloc`.
    pub free: FunctionValue<'ctx>,
    /// `() -> i32`: reports the allocations still live in a test build, and returns 1 when there are any. It is
    /// only present when the checking allocator is in use (`spec/allocators.md`, AL9).
    pub leak_check: Option<FunctionValue<'ctx>>,
    /// `(ptr)`: takes a live block off the checking allocator's list, for state that lasts as long as the process
    /// (the environment of a scheduler worker thread). Only present with the checking allocator.
    pub untrack: Option<FunctionValue<'ctx>>,
    /// `() -> u64`: how many blocks the checking allocator has handed out since the program started, for
    /// `__alloc_count()`. Only present with the checking allocator (`spec/allocators.md`, AL9).
    pub alloc_count: Option<FunctionValue<'ctx>>,
    /// `(ptr, len: usize, out: *String)`
    pub str_to_string: FunctionValue<'ctx>,
    /// `(v: i64, out: *String)`
    pub i64_to_string: FunctionValue<'ctx>,
    /// `(v: i128, out: *String)` and `(v: u128, out: *String)`: the decimal text of a 128-bit integer
    /// (`spec/int128.md`, I128-5).
    pub i128_to_string: FunctionValue<'ctx>,
    pub u128_to_string: FunctionValue<'ctx>,
    /// `(n: i128, d: i128, rem: *i128) -> i128` and the unsigned `(n: u128, d: u128, rem: *u128) -> u128`: the
    /// quotient, with the remainder stored to `rem`. The divisor is not 0 (the caller checks it).
    pub sdivrem128: FunctionValue<'ctx>,
    pub udivrem128: FunctionValue<'ctx>,
    /// `(v: f64, prec: i32, single: bool, out: *String)`: the text of a float, fixed with `prec` digits after the
    /// point, or (`prec < 0`) the shortest scientific text that reads back as the same number.
    pub f64_to_string: FunctionValue<'ctx>,
    /// `(v: i64, out: *String)`
    pub u64_to_string: FunctionValue<'ctx>,
    /// `(c: i32, out: *String)`
    pub char_to_string: FunctionValue<'ctx>,
    /// `(ptr, len: usize, prefix, prefix_len: usize) -> i1`: whether the string starts with `prefix`.
    pub str_starts_with: FunctionValue<'ctx>,
    /// `(ptr, len: usize, c: i32) -> i64`: the byte index of the first `c`, or -1.
    pub str_find_char: FunctionValue<'ctx>,
    /// `(ptr) -> usize`: the length of a NUL-terminated C string (libc `strlen`).
    pub strlen: FunctionValue<'ctx>,
    /// `(ptr, bytes: usize, site, site_len: usize) -> ptr`: resizes an allocation, panicking when it fails.
    pub realloc: FunctionValue<'ctx>,
    /// `(bytes: usize, site, site_len: usize) -> ptr`: `alloc`, but a null pointer when it fails instead of a panic
    /// (`spec/allocators.md`, AL11).
    pub try_alloc: FunctionValue<'ctx>,
    /// `(ptr, bytes, site, site_len) -> ptr`: `realloc`, but a null pointer when it fails. The block it was given
    /// is still valid then (AL11).
    pub try_realloc: FunctionValue<'ctx>,
    /// `(s: *String, c: i32)`: appends one UTF-8 code point.
    pub string_push_char: FunctionValue<'ctx>,
    /// `(ptr, len, ptr2, len2) -> i1`: byte equality.
    pub str_eq: FunctionValue<'ctx>,
    /// `(ptr, len, ptr2, len2) -> i32`: -1, 0, or 1.
    pub str_cmp: FunctionValue<'ctx>,
    /// `(acc: i64, ptr, len: usize) -> i64`: FNV-1a over `len` bytes, continuing from `acc`.
    pub str_hash: FunctionValue<'ctx>,
    /// `(ptr, len, needle, needle_len) -> i64`: the first byte index, or -1.
    pub str_find_str: FunctionValue<'ctx>,
    /// `(ptr, len, out: *i64) -> i1`: parses a signed decimal integer.
    pub parse_i64: FunctionValue<'ctx>,
    /// `(ptr, len, out: *i64) -> i1`: parses an unsigned decimal integer.
    pub parse_u64: FunctionValue<'ctx>,
    /// `(ptr, len, out: *String) -> i32`: reads a whole file; 0, or the OS error code.
    pub read_to_string: FunctionValue<'ctx>,
    /// `(path, path_len, text, text_len) -> i32`: writes a whole file; 0, or the OS error code.
    pub write_file: FunctionValue<'ctx>,
    /// `(path, path_len, read, write, append, truncate, create, create_new) -> i32`: a file descriptor, or -1.
    pub file_open: FunctionValue<'ctx>,
    /// `(fd: i32, out: *List<u8>, max: usize) -> isize`: appends up to `max` bytes and returns the count, or -1.
    pub file_read: FunctionValue<'ctx>,
    /// `(fd: i32, data, len: usize) -> isize`: writes a prefix of the bytes and returns the count, or -1.
    pub file_write: FunctionValue<'ctx>,
    /// `(fd: i32, offset: i64, whence: i32) -> i64`: the new position, or -1.
    pub file_seek: FunctionValue<'ctx>,
    pub file_size: FunctionValue<'ctx>,
    /// `(fd: i32) -> i32`: makes the file's contents durable; 0 on success.
    pub file_sync: FunctionValue<'ctx>,
    /// `(fd: i32, size: u64) -> i32`: sets the file's length; 0 on success.
    pub file_set_len: FunctionValue<'ctx>,
    /// `(fd: i32) -> i32`: closes the descriptor; 0 on success.
    pub file_close: FunctionValue<'ctx>,
    /// `() -> i32`: the OS code of the last failed file operation.
    pub file_error: FunctionValue<'ctx>,
    /// `(path, path_len, out: *List<String>) -> i32`: the names in a directory; 0, or the OS error code.
    pub read_dir: FunctionValue<'ctx>,
    /// Same ABI, but the result owns independent byte lists rather than strings.
    pub read_dir_bytes: FunctionValue<'ctx>,
    /// `(path, path_len, out: *u64) -> i32`: opens a directory for `dir_next`; 0, or the OS error code.
    pub dir_open: FunctionValue<'ctx>,
    /// `(handle: u64, out: *String, kind: *u64) -> i32`: the next name into `out` and its kind code into `kind`; 0,
    /// -1 at the end, or the OS error code.
    pub dir_next: FunctionValue<'ctx>,
    /// `(handle: u64)`: closes a directory handle.
    pub dir_close: FunctionValue<'ctx>,
    /// `(path, path_len) -> i32`: creates one directory; 0, or the OS error code.
    pub create_dir: FunctionValue<'ctx>,
    /// `(path, path_len) -> i32`: removes an empty directory; 0, or the OS error code.
    pub remove_dir: FunctionValue<'ctx>,
    /// `(path, path_len) -> i32`: removes a file or a symbolic link; 0, or the OS error code.
    pub remove_file: FunctionValue<'ctx>,
    /// `(from, from_len, to, to_len) -> i32`: renames a file or a directory, replacing `to`; 0, or the OS error
    /// code.
    pub rename: FunctionValue<'ctx>,
    /// `(path, path_len, out: *RawMetadata) -> i32`: the entry's size, mode, times, and kind; 0, or the OS error
    /// code.
    pub metadata: FunctionValue<'ctx>,
    /// `(fd, out: *RawMetadata) -> i32`: the same fields, from the open descriptor.
    pub file_metadata: FunctionValue<'ctx>,
    /// `(path, path_len, out: *String) -> i32`: the absolute, normalized path; 0, or the OS error code.
    pub canonicalize: FunctionValue<'ctx>,
    /// `(out: *List<String>)`: the process arguments, program name first.
    pub args: FunctionValue<'ctx>,
    /// `(kind: i32) -> i64`: nanoseconds from the real-time clock (kind 0) or the monotonic clock.
    pub clock: FunctionValue<'ctx>,
    /// `() -> i64`: 64 random bits from the operating system.
    pub entropy: FunctionValue<'ctx>,
    /// `(nanos: i64)`: suspends the thread.
    pub sleep: FunctionValue<'ctx>,
    /// `(out: *List<String>)`: every environment entry as `NAME=VALUE`, in the order the system reports them.
    pub env_list: FunctionValue<'ctx>,
    /// `(program, program_len, args, args_len, env, env_len, cwd, cwd_len, command_line, command_line_len,
    /// stdin, stdout, stderr, out: *[i64; 5]) -> i32`: starts a child without a shell. The tuple is
    /// Child process and pipe operations exist only on native targets.
    pub subprocess: Option<SubprocessRuntime<'ctx>>,
    /// `(name, name_len, out: *List<u8>) -> i32`: the raw bytes of an environment variable; 1 when found.
    pub env_get: FunctionValue<'ctx>,
    /// `(name, name_len, value, value_len) -> i32`: 0 on success, 1 for an invalid name, 2 for an invalid value,
    /// and 3 for an operating-system failure.
    pub env_set: FunctionValue<'ctx>,
    /// `(name, name_len) -> i32`: 0 on success, 1 for an invalid name, and 3 for an operating-system failure.
    pub env_remove: FunctionValue<'ctx>,
    /// `(out: *List<u8>) -> i32`: the raw bytes of the working directory; 1 when read.
    pub current_dir: FunctionValue<'ctx>,
    /// `(path, path_len) -> i32`: 0 on success, 1 for an invalid path, and 3 for an operating-system failure.
    pub set_current_dir: FunctionValue<'ctx>,
    /// `(code: i32)`: ends the process.
    pub exit: FunctionValue<'ctx>,
}

pub(crate) struct SubprocessRuntime<'ctx> {
    /// `(pid, process, stdin, stdout, stderr)`; `process` is the Windows process handle and 0 on Unix, and each
    /// pipe handle is 0 when the stream is not piped.
    pub process_spawn: FunctionValue<'ctx>,
    pub process_pipe: FunctionValue<'ctx>,
    pub process_fork: FunctionValue<'ctx>,
    /// `(pid: i32, process: usize) -> i64`: the exit code, `-1` for a failure to wait, or `-(signal + 1)`.
    pub process_wait: FunctionValue<'ctx>,
    /// `(process: usize)`: releases the Windows process handle; a no-op on Unix.
    pub process_close: FunctionValue<'ctx>,
    /// `(handle: usize, out: *String) -> i32`: every byte left in the pipe; 0 on success and -1 on failure.
    pub pipe_read_to_string: FunctionValue<'ctx>,
    /// `(handle: usize, out: *String) -> i32`: one line without its terminator; 0 for a line, 1 for the end with
    /// nothing read, and -1 for a failure.
    pub pipe_read_line: FunctionValue<'ctx>,
    /// `(first: usize, second: usize, out: *[String; 2]) -> i32`: both pipes read to the end in one pass.
    pub pipe_read_both: FunctionValue<'ctx>,
    /// `(handle: usize, ptr, len: usize) -> i32`: writes every byte; 0 on success and -1 on failure.
    pub pipe_write: FunctionValue<'ctx>,
    /// `(handle: usize)`: closes a pipe end; a no-op for handle 0.
    pub pipe_close: FunctionValue<'ctx>,
    /// `(command, command_len, err: *i32) -> i32`: runs a shell command; -1 on failure with the OS error code
    /// in `err`, and the exit code otherwise.
    pub run: FunctionValue<'ctx>,
}

/// Generates the runtime into `module`. `windows` selects the Windows CRT functions, `darwin` the macOS signal
/// structures, and with `aarch64` the platform's system constants (`platform.rs`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn generate<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    usize_ty: IntType<'ctx>,
    string_ty: StructType<'ctx>,
    windows: bool,
    darwin: bool,
    aarch64: bool,
    checking: bool,
    profile_alloc: bool,
) -> GenResult<Runtime<'ctx>> {
    if is_browser(module) {
        crate::browserrt::link_heap(cx, module)?;
    }
    crate::stringrt::link(module, usize_ty.get_bit_width())?;
    let mut g = Gen::new(cx, module, usize_ty, string_ty, windows, darwin, aarch64, checking, profile_alloc);
    g.generate()
}

/// The conventional non-debug frame-table answer, also used by the experimental AOT runtime object.
pub(crate) fn define_empty_frame_info<'ctx>(
    cx: &'ctx Context,
    builder: &Builder<'ctx>,
    lookup: FunctionValue<'ctx>,
) -> GenResult<()> {
    let entry = cx.append_basic_block(lookup, "entry");
    builder.position_at_end(entry);
    builder.build_return(Some(&cx.ptr_type(AddressSpace::default()).const_null())).map_err(llvm_err)?;
    Ok(())
}

/// Define the platform's canonical process provider needed by the Cranelift AOT probe, not the language
/// program or an independent buffering/panic implementation. Only the typed ABI procedures it needs are linked.
/// The caller checks that the target is native and matches both object generators.
#[cfg(feature = "cranelift")]
pub(crate) fn generate_aot_process_support<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    usize_ty: IntType<'ctx>,
    target: carrot_tir::target::Target,
) -> GenResult<()> {
    use crate::runtime_abi::{INSTALL_STACK_GUARD, PANIC_BOUNDS, PANIC_CONTEXT, PREPARE_PROCESS_IO, PRINT};
    use carrot_tir::target::{Arch, Os};
    use inkwell::GlobalVisibility;

    let windows = target.os == Os::Windows;
    if usize_ty.get_bit_width() != 64 || (windows && target.arch != Arch::X86_64) {
        return Err("the Cranelift process runtime requires a supported 64-bit target".into());
    }
    let ptr = cx.ptr_type(AddressSpace::default());
    let string = cx.struct_type(&[ptr.into(), usize_ty.into(), usize_ty.into()], false);
    let mut runtime = Gen::new(
        cx,
        module,
        usize_ty,
        string,
        windows,
        target.os == Os::MacOs,
        target.arch == Arch::Aarch64,
        false,
        false,
    );
    runtime.define_output_lock()?;
    // Windows Cranelift COFF does not carry unwind records for nonleaf frames.
    let base = runtime.base_helpers(!windows)?;
    runtime.define_argument_state()?;
    runtime.print(&base)?;
    runtime.panic_ctx(&base)?;
    runtime.panic_bounds(&base)?;
    if !windows {
        let lookup = module.get_function("carrot_rt_frame_info").ok_or("runtime frame lookup declaration absent")?;
        define_empty_frame_info(cx, &runtime.b, lookup)?;
        lookup.set_linkage(Linkage::Internal);
    }
    macro_rules! export {
        ($abi:expr) => {{
            let abi = &$abi;
            let f = module.get_function(abi.name).ok_or_else(|| format!("runtime did not define {}", abi.name))?;
            if f.get_type() != cx.void_type().fn_type(&abi.llvm_params(cx, usize_ty), false) {
                return Err(format!("wrong runtime ABI signature for {}", abi.name));
            }
            f.set_linkage(Linkage::External);
            if !windows {
                f.as_global_value().set_visibility(GlobalVisibility::Hidden);
            }
            // COFF needs ordinary externally linkable symbols; these are not DLL exports.
        }};
    }
    export!(PREPARE_PROCESS_IO);
    export!(INSTALL_STACK_GUARD);
    export!(PRINT);
    export!(PANIC_CONTEXT);
    export!(PANIC_BOUNDS);
    Ok(())
}

/// Defines the process entry point `main`, which calls the program's `main` and returns 0.
pub(crate) fn define_main<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    program_main: FunctionValue<'ctx>,
    statics: Option<FunctionValue<'ctx>>,
    sanitized: bool,
) -> GenResult<()> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let f =
        module.add_function(process_entry_name(module), i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false), None);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    prepare_main(&b, module, f, statics, sanitized)?;
    b.build_call(program_main, &[], "").map_err(llvm_err)?;
    b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
    finish_browser_entry(cx, module, f)?;
    Ok(())
}

/// Defines a library's initializer (`spec/library.md`, LB6): a global constructor, which runs when the object is loaded
/// before the host calls any export. Apple libraries write directly. Others register a flush at exit before static
/// initialization. The host owns the process arguments and stack guard.
pub(crate) fn define_library_init<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    statics: Option<FunctionValue<'ctx>>,
) -> GenResult<()> {
    let void_ty = cx.void_type();
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let f = module.add_function("carrot.library_init", void_ty.fn_type(&[], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    if let Some(direct) = module.get_global("carrot_rt_out_direct") {
        // Darwin retains atexit slots after dlclose. LLVM lowers global_dtors to __cxa_atexit
        // there too. Select direct writes before any initializer, including for an archived runtime.
        b.build_store(direct.as_pointer_value(), cx.bool_type().const_all_ones()).map_err(llvm_err)?;
    } else if let Some(flush) = module.get_function("carrot_rt_flush_locked") {
        let atexit = libc(module, "atexit", i32_ty.fn_type(&[ptr_ty.into()], false));
        b.build_call(atexit, &[flush.as_global_value().as_pointer_value().into()], "").map_err(llvm_err)?;
    }
    if let Some(init) = statics {
        b.build_call(init, &[], "").map_err(llvm_err)?;
    }
    b.build_return(None).map_err(llvm_err)?;
    if is_android(module) || carrot_tir::target::current().os == carrot_tir::target::Os::Linux {
        // On ELF the loader runs a shared library's constructors from `.init_array` only. LLVM puts
        // `llvm.global_ctors` in `.ctors` on this target: GNU ld folds that into `.init_array`, lld does not, and a
        // shared library's `.ctors` never runs. So the initializer's address goes in `.init_array` directly, and
        // `llvm.used` keeps the entry alive through optimization.
        let entry = module.add_global(ptr_ty, None, "carrot.library_init.entry");
        entry.set_linkage(Linkage::Internal);
        entry.set_initializer(&f.as_global_value().as_pointer_value());
        entry.set_section(Some(".init_array"));
        let used = module.add_global(ptr_ty.array_type(1), None, "llvm.used");
        used.set_linkage(Linkage::Appending);
        used.set_section(Some("llvm.metadata"));
        used.set_initializer(&ptr_ty.const_array(&[entry.as_pointer_value()]));
        return Ok(());
    }
    // `@llvm.global_ctors = appending global [1 x { i32, ptr, ptr }] [{ i32 65535, ptr @init, ptr null }]`: the
    // object's constructors, run by the loader before `main` (or on `dlopen`, or by the Windows CRT for a DLL, or as
    // `__mod_init_func` on macOS).
    let ctor_ty = cx.struct_type(&[i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false);
    let ctor = ctor_ty.const_named_struct(&[
        i32_ty.const_int(65535, false).into(),
        f.as_global_value().as_pointer_value().into(),
        ptr_ty.const_null().into(),
    ]);
    let ctors = module.add_global(ctor_ty.array_type(1), None, "llvm.global_ctors");
    ctors.set_linkage(Linkage::Appending);
    ctors.set_initializer(&ctor_ty.const_array(&[ctor]));
    Ok(())
}

/// Defines `__asan_default_options` for an AddressSanitizer build (`spec/sanitizers.md`, SAN7). The sanitizer reads
/// the string before the environment's `ASAN_OPTIONS`, which still overrides it. Its one default,
/// `allocator_may_return_null=1`, makes a refused allocation a null pointer, as the C heap returns it (AL11): without
/// it the sanitizer aborts on any request above its size limit, which would end a program whose `try_` operations are
/// meant to report that refusal as a value. A test process has a clean environment, so the default is what it gets.
pub(crate) fn define_asan_default_options<'ctx>(cx: &'ctx Context, module: &Module<'ctx>) -> GenResult<()> {
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let f = module.add_function("__asan_default_options", ptr_ty.fn_type(&[], false), None);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let options = b.build_global_string_ptr("allocator_may_return_null=1", "asan.options").map_err(llvm_err)?;
    b.build_return(Some(&options.as_pointer_value())).map_err(llvm_err)?;
    Ok(())
}

/// Defines libFuzzer's two entry points for a `carrot fuzz` build (`spec/fuzz.md`, FZ3): `LLVMFuzzerInitialize`,
/// which prepares the process the way `main` does for a program (the arguments, binary-safe output, the
/// standard-output flush, and the stack guard), and `LLVMFuzzerTestOneInput(data, size)`, which calls the target
/// with the input as a `[u8]` and returns 0. libFuzzer's own `main` drives them; a panic in the target ends the
/// process, and libFuzzer saves the input that caused it.
pub(crate) fn define_fuzz_entry<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    target: FunctionValue<'ctx>,
    usize_ty: IntType<'ctx>,
    statics: Option<FunctionValue<'ctx>>,
    sanitized: bool,
) -> GenResult<()> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let init =
        module.add_function("LLVMFuzzerInitialize", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false), None);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(init, "entry"));
    let argc_ptr = init.get_nth_param(0).expect("argc").into_pointer_value();
    let argv_ptr = init.get_nth_param(1).expect("argv").into_pointer_value();
    let argc = b.build_load(i32_ty, argc_ptr, "argc").map_err(llvm_err)?.into_int_value();
    let argv = b.build_load(ptr_ty, argv_ptr, "argv").map_err(llvm_err)?.into_pointer_value();
    prepare_process(&b, module, argc, argv, sanitized)?;
    // The statics store their values once, before the first input (`spec/globals.md`, GL1).
    if let Some(init) = statics {
        b.build_call(init, &[], "").map_err(llvm_err)?;
    }
    b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

    let one =
        module.add_function("LLVMFuzzerTestOneInput", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false), None);
    b.position_at_end(cx.append_basic_block(one, "entry"));
    let data = one.get_nth_param(0).expect("data").into_pointer_value();
    let size = one.get_nth_param(1).expect("size").into_int_value();
    call_with_bytes(cx, &b, target, data, size, usize_ty)?;
    b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
    Ok(())
}

/// Calls a fuzz target, whose one parameter is a read-only `[u8]` passed by address, with `size` bytes at `data`.
fn call_with_bytes<'ctx>(
    cx: &'ctx Context,
    b: &Builder<'ctx>,
    target: FunctionValue<'ctx>,
    data: PointerValue<'ctx>,
    size: IntValue<'ctx>,
    usize_ty: IntType<'ctx>,
) -> GenResult<()> {
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let slice_ty = cx.struct_type(&[ptr_ty.into(), usize_ty.into()], false);
    let slot = b.build_alloca(slice_ty, "data").map_err(llvm_err)?;
    let mut value = slice_ty.get_undef();
    value = b.build_insert_value(value, data, 0, "").map_err(llvm_err)?.into_struct_value();
    value = b.build_insert_value(value, size, 1, "").map_err(llvm_err)?.into_struct_value();
    b.build_store(slot, value).map_err(llvm_err)?;
    b.build_call(target, &[slot.into()], "").map_err(llvm_err)?;
    Ok(())
}

/// Reads the whole file at the C string `path` into a fresh `malloc` buffer, for a fuzz replay (`spec/fuzz.md`,
/// FZ6), and returns the buffer and its length. A file that cannot be opened makes `f` return 4.
fn read_input_file<'ctx>(
    cx: &'ctx Context,
    b: &Builder<'ctx>,
    module: &Module<'ctx>,
    f: FunctionValue<'ctx>,
    path: PointerValue<'ctx>,
    usize_ty: IntType<'ctx>,
    windows: bool,
) -> GenResult<(PointerValue<'ctx>, IntValue<'ctx>)> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    // C's `long` is 32 bits on Windows and 64 bits elsewhere; an input is far smaller than either limit.
    let long_ty = if windows { i32_ty } else { cx.i64_type() };
    let fopen = platform::fopen(cx, module);
    let fseek = libc(module, "fseek", i32_ty.fn_type(&[ptr_ty.into(), long_ty.into(), i32_ty.into()], false));
    let ftell = libc(module, "ftell", long_ty.fn_type(&[ptr_ty.into()], false));
    let fread = libc(
        module,
        "fread",
        usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
    );
    let fclose = libc(module, "fclose", i32_ty.fn_type(&[ptr_ty.into()], false));
    let malloc = libc(module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
    let mode = b.build_global_string_ptr("rb", "fuzz.mode").map_err(llvm_err)?.as_pointer_value();
    let file = b
        .build_call(fopen, &[path.into(), mode.into()], "file")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("fopen returns a pointer")
        .into_pointer_value();
    let missing = b.build_is_null(file, "missing").map_err(llvm_err)?;
    let fail = cx.append_basic_block(f, "input.missing");
    let read = cx.append_basic_block(f, "input.read");
    b.build_conditional_branch(missing, fail, read).map_err(llvm_err)?;
    b.position_at_end(fail);
    b.build_return(Some(&i32_ty.const_int(4, false))).map_err(llvm_err)?;
    b.position_at_end(read);
    const SEEK_SET: u64 = 0;
    const SEEK_END: u64 = 2;
    let to_end = [file.into(), long_ty.const_zero().into(), i32_ty.const_int(SEEK_END, false).into()];
    b.build_call(fseek, &to_end, "").map_err(llvm_err)?;
    let end = b
        .build_call(ftell, &[file.into()], "end")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("ftell returns a long")
        .into_int_value();
    let rewind = [file.into(), long_ty.const_zero().into(), i32_ty.const_int(SEEK_SET, false).into()];
    b.build_call(fseek, &rewind, "").map_err(llvm_err)?;
    let len = b.build_int_s_extend_or_bit_cast(end, usize_ty, "len").map_err(llvm_err)?;
    // One spare byte, so an empty input still gets a real allocation.
    let size = b.build_int_add(len, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
    let buffer = b
        .build_call(malloc, &[size.into()], "buffer")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("malloc returns a pointer")
        .into_pointer_value();
    let got = b
        .build_call(fread, &[buffer.into(), usize_ty.const_int(1, false).into(), len.into(), file.into()], "got")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("fread returns a count")
        .into_int_value();
    b.build_call(fclose, &[file.into()], "").map_err(llvm_err)?;
    Ok((buffer, got))
}

/// Defines the process entry point of a `carrot test` binary. The driver starts it once per test with the test's
/// index as the only argument; this selects that test, calls it, and returns 0 when it passed and 1 when an
/// `assert` failed. Running one test per process is what makes a panic abort only the running test. A missing or
/// unknown index returns 2 or 3, which the driver reports as an error of its own. The indices after the tests are
/// the fuzz targets, replayed on the file named by the second argument (`spec/fuzz.md`, FZ6): the target runs on
/// the file's bytes and 0 is returned when it finishes; an unreadable file returns 4.
#[allow(clippy::too_many_arguments)]
pub(crate) fn define_test_main<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    tests: &[FunctionValue<'ctx>],
    fuzzes: &[FunctionValue<'ctx>],
    hooks: &[FunctionValue<'ctx>],
    usize_ty: IntType<'ctx>,
    leak_check: Option<FunctionValue<'ctx>>,
    statics: Option<FunctionValue<'ctx>>,
    windows: bool,
    sanitized: bool,
    jit_dispatch: bool,
) -> GenResult<()> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let f =
        module.add_function(process_entry_name(module), i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false), None);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    prepare_main(&b, module, f, statics, sanitized)?;

    let argc = f.get_nth_param(0).expect("main has argc").into_int_value();
    let argv = f.get_nth_param(1).expect("main has argv").into_pointer_value();
    let has_arg =
        b.build_int_compare(IntPredicate::SGT, argc, i32_ty.const_int(1, false), "has_arg").map_err(llvm_err)?;
    let parse = cx.append_basic_block(f, "parse");
    let missing = cx.append_basic_block(f, "missing");
    b.build_conditional_branch(has_arg, parse, missing).map_err(llvm_err)?;
    b.position_at_end(missing);
    b.build_return(Some(&i32_ty.const_int(2, false))).map_err(llvm_err)?;

    b.position_at_end(parse);
    let slot =
        unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(1, false)], "arg") }.map_err(llvm_err)?;
    let arg = b.build_load(ptr_ty, slot, "arg").map_err(llvm_err)?.into_pointer_value();
    // `atoi` returns `int` on every CRT, so the index does not depend on the size of C's `long`.
    let atoi = platform::atoi(cx, module);
    let index = b
        .build_call(atoi, &[arg.into()], "index")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("atoi returns an int")
        .into_int_value();

    // A mixed JIT keeps Result ABI and leak checking in these canonical shims. Cranelift
    // receives only a bounds-checked table of () -> i32 pointers; it never guesses enum layout.
    let mut wrappers = Vec::new();
    let continuation = if jit_dispatch && !tests.is_empty() {
        let callback_ty = i32_ty.fn_type(&[], false);
        for i in 0..tests.len() {
            wrappers.push(module.add_function(
                &format!("carrot.jit.test.case.{i}"),
                callback_ty,
                Some(Linkage::Internal),
            ));
        }
        let entries: Vec<_> = wrappers.iter().map(|f| f.as_global_value().as_pointer_value()).collect();
        let data = ptr_ty.const_array(&entries);
        let table = module.add_global(data.get_type(), None, "carrot.jit.test.table");
        table.set_linkage(Linkage::Private);
        table.set_constant(true);
        table.set_initializer(&data);
        let size = u32::try_from(tests.len()).map_err(|_| "too many test cases for JIT")?;
        let dispatch = module.add_function(
            "__carrot.jit.dispatch",
            i32_ty.fn_type(&[i32_ty.into(), i32_ty.into(), ptr_ty.into()], false),
            Some(Linkage::External),
        );
        let result = b
            .build_call(
                dispatch,
                &[index.into(), i32_ty.const_int(u64::from(size), false).into(), table.as_pointer_value().into()],
                "case.code",
            )
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("dispatch returns i32")
            .into_int_value();
        let found =
            b.build_int_compare(IntPredicate::NE, result, i32_ty.const_all_ones(), "ordinary").map_err(llvm_err)?;
        let done = cx.append_basic_block(f, "dispatched");
        let other = cx.append_basic_block(f, "nonordinary");
        b.build_conditional_branch(found, done, other).map_err(llvm_err)?;
        b.position_at_end(done);
        b.build_return(Some(&result)).map_err(llvm_err)?;
        Some(other)
    } else {
        None
    };
    for (i, test) in tests.iter().enumerate() {
        let owner = wrappers.get(i).copied().unwrap_or(f);
        let next = if continuation.is_some() {
            b.position_at_end(cx.append_basic_block(owner, "entry"));
            None
        } else {
            let case = cx.append_basic_block(f, &format!("test.{i}"));
            let next = cx.append_basic_block(f, &format!("next.{i}"));
            let is = b
                .build_int_compare(IntPredicate::EQ, index, i32_ty.const_int(i as u64, false), "")
                .map_err(llvm_err)?;
            b.build_conditional_branch(is, case, next).map_err(llvm_err)?;
            b.position_at_end(case);
            Some(next)
        };
        if let Some(start) = module.get_function(crate::perf_metrics::BEGIN) {
            b.build_call(start, &[], "").map_err(llvm_err)?;
        }
        let result = b
            .build_call(*test, &[], "result")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("a test returns its Result")
            .into_struct_value();
        if let Some(finish) = module.get_function(crate::perf_metrics::END) {
            b.build_call(finish, &[], "").map_err(llvm_err)?;
        }
        // `Result.Ok` is variant 0 of `std`'s enum: the tag is zero.
        let tag = b.build_extract_value(result, 0, "tag").map_err(llvm_err)?.into_int_value();
        let ok = b.build_int_compare(IntPredicate::EQ, tag, i32_ty.const_zero(), "ok").map_err(llvm_err)?;
        // A test that passed is checked for leaked allocations: the checking allocator reports them on standard
        // error and the test fails (`spec/allocators.md`, AL9). A test that already failed keeps its own verdict.
        let pass = cx.append_basic_block(owner, &format!("pass.{i}"));
        let fail = cx.append_basic_block(owner, &format!("fail.{i}"));
        b.build_conditional_branch(ok, pass, fail).map_err(llvm_err)?;
        b.position_at_end(pass);
        let code = match leak_check {
            Some(check) => {
                let leaked = b
                    .build_call(check, &[], "leaked")
                    .map_err(llvm_err)?
                    .try_as_basic_value()
                    .basic()
                    .expect("the leak check returns an int")
                    .into_int_value();
                let nonzero =
                    b.build_int_compare(IntPredicate::NE, leaked, i32_ty.const_zero(), "").map_err(llvm_err)?;
                b.build_select(nonzero, i32_ty.const_int(1, false), i32_ty.const_zero(), "code")
                    .map_err(llvm_err)?
                    .into_int_value()
            }
            None => i32_ty.const_zero(),
        };
        b.build_return(Some(&code)).map_err(llvm_err)?;
        b.position_at_end(fail);
        b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        if let Some(next) = next {
            b.position_at_end(next);
        }
    }
    if let Some(next) = continuation {
        b.position_at_end(next);
    }
    for (j, fuzz) in fuzzes.iter().enumerate() {
        let i = tests.len() + j;
        let case = cx.append_basic_block(f, &format!("fuzz.{j}"));
        let next = cx.append_basic_block(f, &format!("fuzz.next.{j}"));
        let is =
            b.build_int_compare(IntPredicate::EQ, index, i32_ty.const_int(i as u64, false), "").map_err(llvm_err)?;
        b.build_conditional_branch(is, case, next).map_err(llvm_err)?;
        b.position_at_end(case);
        let has_path =
            b.build_int_compare(IntPredicate::SGT, argc, i32_ty.const_int(2, false), "has_path").map_err(llvm_err)?;
        let read = cx.append_basic_block(f, &format!("fuzz.read.{j}"));
        b.build_conditional_branch(has_path, read, missing).map_err(llvm_err)?;
        b.position_at_end(read);
        let slot =
            unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(2, false)], "path") }.map_err(llvm_err)?;
        let path = b.build_load(ptr_ty, slot, "path").map_err(llvm_err)?.into_pointer_value();
        let (data, size) = read_input_file(cx, &b, module, f, path, usize_ty, windows)?;
        call_with_bytes(cx, &b, *fuzz, data, size, usize_ty)?;
        let free = libc(module, "free", cx.void_type().fn_type(&[ptr_ty.into()], false));
        b.build_call(free, &[data.into()], "").map_err(llvm_err)?;
        // Like a passing test, a replay that finishes is checked for leaked allocations (AL9).
        let code = match leak_check {
            Some(check) => {
                let leaked = b
                    .build_call(check, &[], "leaked")
                    .map_err(llvm_err)?
                    .try_as_basic_value()
                    .basic()
                    .expect("the leak check returns an int")
                    .into_int_value();
                let nonzero =
                    b.build_int_compare(IntPredicate::NE, leaked, i32_ty.const_zero(), "").map_err(llvm_err)?;
                b.build_select(nonzero, i32_ty.const_int(1, false), i32_ty.const_zero(), "code")
                    .map_err(llvm_err)?
                    .into_int_value()
            }
            None => i32_ty.const_zero(),
        };
        b.build_return(Some(&code)).map_err(llvm_err)?;
        b.position_at_end(next);
    }
    for (h, hook) in hooks.iter().enumerate() {
        let neg = (-(h as i32 + 1)) as u64;
        let case = cx.append_basic_block(f, &format!("hook.{h}"));
        let next = cx.append_basic_block(f, &format!("hook.next.{h}"));
        let is = b.build_int_compare(IntPredicate::EQ, index, i32_ty.const_int(neg, true), "").map_err(llvm_err)?;
        b.build_conditional_branch(is, case, next).map_err(llvm_err)?;
        b.position_at_end(case);
        let call = b.build_call(*hook, &[], "hook_res").map_err(llvm_err)?;
        let code = if let Some(inkwell::values::BasicValueEnum::StructValue(result)) = call.try_as_basic_value().basic()
        {
            let tag = b.build_extract_value(result, 0, "tag").map_err(llvm_err)?.into_int_value();
            let ok = b.build_int_compare(IntPredicate::EQ, tag, i32_ty.const_zero(), "ok").map_err(llvm_err)?;
            b.build_select(ok, i32_ty.const_zero(), i32_ty.const_int(1, false), "code")
                .map_err(llvm_err)?
                .into_int_value()
        } else {
            i32_ty.const_zero()
        };
        b.build_return(Some(&code)).map_err(llvm_err)?;
        b.position_at_end(next);
    }
    b.build_return(Some(&i32_ty.const_int(3, false))).map_err(llvm_err)?;
    finish_browser_entry(cx, module, f)?;
    Ok(())
}

/// The process entry point of a `carrot bench` binary (`spec/bench.md`, BN4). The runner starts it once per
/// measured bench with the bench's index and a mode:
///
/// * `<index> measure <warmup-ms> <sample-count> <sample-ms>`: warms the bench up for the given milliseconds,
///   times one call to choose how many iterations one sample holds, collects that many samples, and prints one
///   machine-readable line with the iteration count and each sample's total nanoseconds.
/// * `<index> profile`: calls the bench in a loop with no timing at all, so an external profiler can attach
///   (`spec/bench.md`, BN10); the runner stops the process when the requested time is up.
///
/// The result line is `carrot-bench-result: <iters> <sample-1> <sample-2> ...`, written through the buffered
/// standard output (`carrot_rt_print`) and flushed by the runtime's `atexit`. The runner reads the last such line,
/// so a bench that prints is tolerated, even though it should not. A missing argument returns 2, an unknown index
/// 3, an unknown mode 4.
pub(crate) fn define_bench_main<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    benches: &[FunctionValue<'ctx>],
    rt: &Runtime<'ctx>,
    statics: Option<FunctionValue<'ctx>>,
    sanitized: bool,
) -> GenResult<()> {
    let (i32_ty, i64_ty, ptr_ty, void_ty) =
        (cx.i32_type(), cx.i64_type(), cx.ptr_type(AddressSpace::default()), cx.void_type());
    let run_for = bench_run_for(cx, module, rt.clock)?;
    let sample = bench_sample(cx, module, rt.clock)?;
    let f =
        module.add_function(process_entry_name(module), i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false), None);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    prepare_main(&b, module, f, statics, sanitized)?;
    let argc = f.get_nth_param(0).expect("main has argc").into_int_value();
    let argv = f.get_nth_param(1).expect("main has argv").into_pointer_value();
    let has_mode =
        b.build_int_compare(IntPredicate::SGT, argc, i32_ty.const_int(2, false), "has.mode").map_err(llvm_err)?;
    let parse = cx.append_basic_block(f, "parse");
    let missing = cx.append_basic_block(f, "missing");
    b.build_conditional_branch(has_mode, parse, missing).map_err(llvm_err)?;
    b.position_at_end(missing);
    b.build_return(Some(&i32_ty.const_int(2, false))).map_err(llvm_err)?;

    b.position_at_end(parse);
    let slot =
        unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(1, false)], "arg") }.map_err(llvm_err)?;
    let arg = b.build_load(ptr_ty, slot, "index.arg").map_err(llvm_err)?.into_pointer_value();
    // `atoi` returns `int` on every CRT, so the index does not depend on the size of C's `long`.
    let atoi = platform::atoi(cx, module);
    let index = b
        .build_call(atoi, &[arg.into()], "index")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("atoi returns an int")
        .into_int_value();
    let mode_slot =
        unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(2, false)], "arg") }.map_err(llvm_err)?;
    let mode = b.build_load(ptr_ty, mode_slot, "mode.arg").map_err(llvm_err)?.into_pointer_value();

    let bad_mode = cx.append_basic_block(f, "bad.mode");
    let missing_args = cx.append_basic_block(f, "missing.args");
    for (i, bench) in benches.iter().enumerate() {
        let bench_ptr = bench.as_global_value().as_pointer_value();
        let case = cx.append_basic_block(f, &format!("bench.{i}"));
        let next = cx.append_basic_block(f, &format!("next.{i}"));
        let is =
            b.build_int_compare(IntPredicate::EQ, index, i32_ty.const_int(i as u64, false), "").map_err(llvm_err)?;
        b.build_conditional_branch(is, case, next).map_err(llvm_err)?;
        b.position_at_end(case);
        if let Some(start) = module.get_function(crate::perf_metrics::BEGIN) {
            // A separately compiled probe calls the selected bench exactly once. Never mix these
            // atomic counters into its ordinary calibration / warmup / timed samples.
            b.build_call(start, &[], "").map_err(llvm_err)?;
            b.build_call(*bench, &[], "").map_err(llvm_err)?;
            b.build_call(module.get_function(crate::perf_metrics::END).expect("paired counters"), &[], "")
                .map_err(llvm_err)?;
            b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
            b.position_at_end(next);
            continue;
        }
        // The mode is spelled by the runner; its first letter is enough to tell the two apart.
        let first = b.build_load(cx.i8_type(), mode, "mode.0").map_err(llvm_err)?.into_int_value();
        let is_profile = b
            .build_int_compare(IntPredicate::EQ, first, cx.i8_type().const_int(b'p' as u64, false), "")
            .map_err(llvm_err)?;
        let is_measure = b
            .build_int_compare(IntPredicate::EQ, first, cx.i8_type().const_int(b'm' as u64, false), "")
            .map_err(llvm_err)?;
        let profile = cx.append_basic_block(f, &format!("profile.{i}"));
        let maybe_measure = cx.append_basic_block(f, &format!("mode.{i}"));
        let measure = cx.append_basic_block(f, &format!("measure.{i}"));
        b.build_conditional_branch(is_profile, profile, maybe_measure).map_err(llvm_err)?;
        b.position_at_end(maybe_measure);
        b.build_conditional_branch(is_measure, measure, bad_mode).map_err(llvm_err)?;

        // Profiling: with an optional duration in milliseconds (`argv[3]`, used by `carrot profile --bench`), run
        // for that duration and return 0 so `atexit` flushes the CPU profile trace; without it (`carrot bench
        // --profile-time`), call the bench forever with no clock in the loop at all.
        b.position_at_end(profile);
        let has_dur =
            b.build_int_compare(IntPredicate::SGT, argc, i32_ty.const_int(3, false), "has.dur").map_err(llvm_err)?;
        let profile_timed = cx.append_basic_block(f, &format!("profile.timed.{i}"));
        let profile_loop = cx.append_basic_block(f, &format!("profile.loop.{i}"));
        b.build_conditional_branch(has_dur, profile_timed, profile_loop).map_err(llvm_err)?;

        b.position_at_end(profile_timed);
        let dur_slot = unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(3, false)], "dur.arg") }
            .map_err(llvm_err)?;
        let dur_arg = b.build_load(ptr_ty, dur_slot, "dur.arg").map_err(llvm_err)?.into_pointer_value();
        let dur_ms32 = b
            .build_call(atoi, &[dur_arg.into()], "dur.ms")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("atoi returns an int")
            .into_int_value();
        let dur_ms = b.build_int_cast_sign_flag(dur_ms32, i64_ty, true, "dur.ms64").map_err(llvm_err)?;
        let dur_ns = b.build_int_mul(dur_ms, i64_ty.const_int(1_000_000, false), "dur.ns").map_err(llvm_err)?;
        b.build_call(run_for, &[bench_ptr.into(), dur_ns.into()], "").map_err(llvm_err)?;
        b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

        b.position_at_end(profile_loop);
        let bench_ty = void_ty.fn_type(&[], false);
        b.build_indirect_call(bench_ty, bench_ptr, &[], "").map_err(llvm_err)?;
        b.build_unconditional_branch(profile_loop).map_err(llvm_err)?;

        b.position_at_end(measure);
        let has_args =
            b.build_int_compare(IntPredicate::SGT, argc, i32_ty.const_int(5, false), "has.args").map_err(llvm_err)?;
        let args = cx.append_basic_block(f, &format!("args.{i}"));
        b.build_conditional_branch(has_args, args, missing_args).map_err(llvm_err)?;
        b.position_at_end(args);
        let read_int = |n: u64, name: &str| -> GenResult<IntValue<'ctx>> {
            let slot = unsafe { b.build_in_bounds_gep(ptr_ty, argv, &[i32_ty.const_int(n, false)], name) }
                .map_err(llvm_err)?;
            let arg = b.build_load(ptr_ty, slot, name).map_err(llvm_err)?.into_pointer_value();
            let value = b
                .build_call(atoi, &[arg.into()], name)
                .map_err(llvm_err)?
                .try_as_basic_value()
                .basic()
                .expect("atoi returns an int")
                .into_int_value();
            b.build_int_cast_sign_flag(value, i64_ty, true, name).map_err(llvm_err)
        };
        let warmup = read_int(3, "warmup")?;
        let samples = read_int(4, "samples")?;
        let sample_ms = read_int(5, "sample.ms")?;
        let nanos_per_ms = i64_ty.const_int(1_000_000, false);
        let warmup_ns = b.build_int_mul(warmup, nanos_per_ms, "warmup.ns").map_err(llvm_err)?;
        let target_ns = b.build_int_mul(sample_ms, nanos_per_ms, "target.ns").map_err(llvm_err)?;
        // Warm up (at least one call), then time growing batches until one takes a millisecond, so the clock's
        // granularity cannot swamp the estimate: a call measured alone would look ~25 ns however fast it is.
        b.build_call(run_for, &[bench_ptr.into(), warmup_ns.into()], "").map_err(llvm_err)?;
        let batch_at = b.build_alloca(i64_ty, "batch").map_err(llvm_err)?;
        b.build_store(batch_at, i64_ty.const_int(1, false)).map_err(llvm_err)?;
        let taken_at = b.build_alloca(i64_ty, "taken").map_err(llvm_err)?;
        b.build_store(taken_at, i64_ty.const_zero()).map_err(llvm_err)?;
        let cal_head = cx.append_basic_block(f, &format!("calibrate.{i}"));
        let cal_grow = cx.append_basic_block(f, &format!("calibrate.grow.{i}"));
        let cal_done = cx.append_basic_block(f, &format!("calibrated.{i}"));
        b.build_unconditional_branch(cal_head).map_err(llvm_err)?;
        b.position_at_end(cal_head);
        let batch = b.build_load(i64_ty, batch_at, "batch").map_err(llvm_err)?.into_int_value();
        let taken = b
            .build_call(sample, &[bench_ptr.into(), batch.into()], "cal")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("sample returns i64")
            .into_int_value();
        b.build_store(taken_at, taken).map_err(llvm_err)?;
        let long_enough = b
            .build_int_compare(IntPredicate::SGE, taken, i64_ty.const_int(CALIBRATION_NS, false), "")
            .map_err(llvm_err)?;
        let too_many =
            b.build_int_compare(IntPredicate::SGE, batch, i64_ty.const_int(BATCH_MAX, false), "").map_err(llvm_err)?;
        let ready = b.build_or(long_enough, too_many, "").map_err(llvm_err)?;
        b.build_conditional_branch(ready, cal_done, cal_grow).map_err(llvm_err)?;
        b.position_at_end(cal_grow);
        let grown = b.build_int_mul(batch, i64_ty.const_int(4, false), "").map_err(llvm_err)?;
        b.build_store(batch_at, grown).map_err(llvm_err)?;
        b.build_unconditional_branch(cal_head).map_err(llvm_err)?;
        b.position_at_end(cal_done);
        let batch = b.build_load(i64_ty, batch_at, "batch").map_err(llvm_err)?.into_int_value();
        let taken = b.build_load(i64_ty, taken_at, "taken").map_err(llvm_err)?.into_int_value();
        // A clock that read no time at all (the coarsest timers) must not divide by zero.
        let idle = b.build_int_compare(IntPredicate::SLT, taken, i64_ty.const_int(1, false), "").map_err(llvm_err)?;
        let taken =
            b.build_select(idle, i64_ty.const_int(1, false), taken, "taken").map_err(llvm_err)?.into_int_value();
        // `iters = target_ns * batch / taken`, split so the product cannot overflow: the batches that stop the
        // loop take at least a millisecond, so `target_ns / taken` is at most about a million.
        let whole = b.build_int_unsigned_div(target_ns, taken, "").map_err(llvm_err)?;
        let rest = b.build_int_unsigned_rem(target_ns, taken, "").map_err(llvm_err)?;
        let scaled = b.build_int_mul(rest, batch, "").map_err(llvm_err)?;
        let part = b.build_int_unsigned_div(scaled, taken, "").map_err(llvm_err)?;
        let whole_batch = b.build_int_mul(whole, batch, "").map_err(llvm_err)?;
        let iters = b.build_int_add(whole_batch, part, "iters").map_err(llvm_err)?;
        let none = b.build_int_compare(IntPredicate::SLT, iters, i64_ty.const_int(1, false), "").map_err(llvm_err)?;
        let iters =
            b.build_select(none, i64_ty.const_int(1, false), iters, "iters").map_err(llvm_err)?.into_int_value();
        // Collect one total per sample, then print the result line.
        let buf = b.build_array_alloca(i64_ty, samples, "sample.buf").map_err(llvm_err)?;
        let at = b.build_alloca(i64_ty, "i").map_err(llvm_err)?;
        b.build_store(at, i64_ty.const_zero()).map_err(llvm_err)?;
        let head = cx.append_basic_block(f, &format!("sample.{i}"));
        let body = cx.append_basic_block(f, &format!("sample.body.{i}"));
        let report = cx.append_basic_block(f, &format!("report.{i}"));
        b.build_unconditional_branch(head).map_err(llvm_err)?;
        b.position_at_end(head);
        let i = b.build_load(i64_ty, at, "i").map_err(llvm_err)?.into_int_value();
        let done = b.build_int_compare(IntPredicate::SGE, i, samples, "").map_err(llvm_err)?;
        b.build_conditional_branch(done, report, body).map_err(llvm_err)?;
        b.position_at_end(body);
        let total = b
            .build_call(sample, &[bench_ptr.into(), iters.into()], "total")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("sample returns i64")
            .into_int_value();
        let slot = unsafe { b.build_in_bounds_gep(i64_ty, buf, &[i], "slot") }.map_err(llvm_err)?;
        b.build_store(slot, total).map_err(llvm_err)?;
        b.build_store(at, b.build_int_add(i, i64_ty.const_int(1, false), "").map_err(llvm_err)?).map_err(llvm_err)?;
        b.build_unconditional_branch(head).map_err(llvm_err)?;

        b.position_at_end(report);
        let marker = bench_bytes(cx, module, "carrot.bench.marker", b"carrot-bench-result: ");
        bench_print_str(&b, rt.print, marker, b"carrot-bench-result: ".len(), false)?;
        bench_print_num(cx, &b, module, rt, iters)?;
        let j_at = b.build_alloca(i64_ty, "j").map_err(llvm_err)?;
        b.build_store(j_at, i64_ty.const_zero()).map_err(llvm_err)?;
        let num_head = cx.append_basic_block(f, &format!("nums.{i}"));
        let num_body = cx.append_basic_block(f, &format!("nums.body.{i}"));
        let finish = cx.append_basic_block(f, &format!("finish.{i}"));
        b.build_unconditional_branch(num_head).map_err(llvm_err)?;
        b.position_at_end(num_head);
        let j = b.build_load(i64_ty, j_at, "j").map_err(llvm_err)?.into_int_value();
        let printed = b.build_int_compare(IntPredicate::SGE, j, samples, "").map_err(llvm_err)?;
        b.build_conditional_branch(printed, finish, num_body).map_err(llvm_err)?;
        b.position_at_end(num_body);
        let space = bench_bytes(cx, module, "carrot.bench.space", b" ");
        bench_print_str(&b, rt.print, space, 1, false)?;
        let slot = unsafe { b.build_in_bounds_gep(i64_ty, buf, &[j], "value") }.map_err(llvm_err)?;
        let value = b.build_load(i64_ty, slot, "sample").map_err(llvm_err)?.into_int_value();
        bench_print_num(cx, &b, module, rt, value)?;
        b.build_store(j_at, b.build_int_add(j, i64_ty.const_int(1, false), "").map_err(llvm_err)?).map_err(llvm_err)?;
        b.build_unconditional_branch(num_head).map_err(llvm_err)?;
        b.position_at_end(finish);
        // The trailing newline completes the line; the runtime's `atexit` flush flushes the buffer.
        b.build_call(
            rt.print,
            &[
                i32_ty.const_int(1, false).into(),
                marker.into(),
                i64_ty.const_int(0, false).into(),
                i32_ty.const_int(1, false).into(),
            ],
            "",
        )
        .map_err(llvm_err)?;
        b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        b.position_at_end(next);
    }
    // After the last bench's dispatch chain: an unknown index. The shared mode-failure blocks end here too, so
    // each is terminated once however many benches there are.
    b.build_return(Some(&i32_ty.const_int(3, false))).map_err(llvm_err)?;
    b.position_at_end(missing_args);
    b.build_return(Some(&i32_ty.const_int(2, false))).map_err(llvm_err)?;
    b.position_at_end(bad_mode);
    b.build_return(Some(&i32_ty.const_int(4, false))).map_err(llvm_err)?;
    Ok(())
}

/// Keeps the timing loops out of `main`: inlined there, the optimizer sees which bench the pointer names, inlines
/// it, and deletes the loop of an empty bench, which then measures no time at all.
fn mark_noinline<'ctx>(cx: &'ctx Context, f: FunctionValue<'ctx>) {
    f.add_attribute(AttributeLoc::Function, cx.create_enum_attribute(Attribute::get_named_enum_kind_id("noinline"), 0));
}

/// `carrot_bench_run_for(bench: ptr, nanos: i64)`: calls the bench until `nanos` of the monotonic clock have
/// passed, always at least once, so a zero warmup still primes the code once (`spec/bench.md`, BN4).
fn bench_run_for<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    clock: FunctionValue<'ctx>,
) -> GenResult<FunctionValue<'ctx>> {
    let (i64_ty, ptr_ty, void_ty) = (cx.i64_type(), cx.ptr_type(AddressSpace::default()), cx.void_type());
    let f = module.add_function("carrot_bench_run_for", void_ty.fn_type(&[ptr_ty.into(), i64_ty.into()], false), None);
    mark_noinline(cx, f);
    let bench = f.get_nth_param(0).expect("the bench pointer").into_pointer_value();
    let nanos = f.get_nth_param(1).expect("the nanosecond budget").into_int_value();
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let start = clock_now(&b, clock, "start")?;
    let head = cx.append_basic_block(f, "loop");
    let done = cx.append_basic_block(f, "done");
    b.build_unconditional_branch(head).map_err(llvm_err)?;
    b.position_at_end(head);
    b.build_indirect_call(void_ty.fn_type(&[], false), bench, &[], "").map_err(llvm_err)?;
    let now = clock_now(&b, clock, "now")?;
    let elapsed = b.build_int_sub(now, start, "elapsed").map_err(llvm_err)?;
    let over = b.build_int_compare(IntPredicate::SGE, elapsed, nanos, "").map_err(llvm_err)?;
    b.build_conditional_branch(over, done, head).map_err(llvm_err)?;
    b.position_at_end(done);
    b.build_return(None).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_bench_sample(bench: ptr, iters: i64) -> i64`: one timed sample — `iters` calls of the bench and the
/// total nanoseconds they took (`spec/bench.md`, BN4).
fn bench_sample<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    clock: FunctionValue<'ctx>,
) -> GenResult<FunctionValue<'ctx>> {
    let (i64_ty, ptr_ty, void_ty) = (cx.i64_type(), cx.ptr_type(AddressSpace::default()), cx.void_type());
    let f = module.add_function("carrot_bench_sample", i64_ty.fn_type(&[ptr_ty.into(), i64_ty.into()], false), None);
    mark_noinline(cx, f);
    let bench = f.get_nth_param(0).expect("the bench pointer").into_pointer_value();
    let iters = f.get_nth_param(1).expect("the iteration count").into_int_value();
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let start = clock_now(&b, clock, "start")?;
    let at = b.build_alloca(i64_ty, "count").map_err(llvm_err)?;
    b.build_store(at, i64_ty.const_zero()).map_err(llvm_err)?;
    let head = cx.append_basic_block(f, "loop");
    let body = cx.append_basic_block(f, "body");
    let done = cx.append_basic_block(f, "done");
    b.build_unconditional_branch(head).map_err(llvm_err)?;
    b.position_at_end(head);
    let count = b.build_load(i64_ty, at, "count").map_err(llvm_err)?.into_int_value();
    let over = b.build_int_compare(IntPredicate::SGE, count, iters, "").map_err(llvm_err)?;
    b.build_conditional_branch(over, done, body).map_err(llvm_err)?;
    b.position_at_end(body);
    b.build_indirect_call(void_ty.fn_type(&[], false), bench, &[], "").map_err(llvm_err)?;
    b.build_store(at, b.build_int_add(count, i64_ty.const_int(1, false), "").map_err(llvm_err)?).map_err(llvm_err)?;
    b.build_unconditional_branch(head).map_err(llvm_err)?;
    b.position_at_end(done);
    let now = clock_now(&b, clock, "now")?;
    b.build_return(Some(&b.build_int_sub(now, start, "total").map_err(llvm_err)?)).map_err(llvm_err)?;
    Ok(f)
}

/// The monotonic clock's current nanoseconds.
fn clock_now<'ctx>(b: &Builder<'ctx>, clock: FunctionValue<'ctx>, name: &str) -> GenResult<IntValue<'ctx>> {
    let i32_ty = b.get_insert_block().expect("positioned").get_context().i32_type();
    let now = b.build_call(clock, &[i32_ty.const_int(1, false).into()], name).map_err(llvm_err)?;
    Ok(now.try_as_basic_value().basic().expect("the clock returns i64").into_int_value())
}

/// A private constant global holding `bytes`, named so the module's IR stays readable.
fn bench_bytes<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, name: &str, bytes: &[u8]) -> PointerValue<'ctx> {
    let data = cx.const_string(bytes, false);
    let global = module.add_global(data.get_type(), None, name);
    global.set_initializer(&data);
    global.set_constant(true);
    global.set_linkage(Linkage::Private);
    global.set_unnamed_addr(true);
    global.as_pointer_value()
}

/// Writes `bytes` to the buffered standard output through `print` (`carrot_rt_print`), with a trailing newline
/// when `newline` is set.
fn bench_print_str<'ctx>(
    b: &Builder<'ctx>,
    print: FunctionValue<'ctx>,
    ptr: PointerValue<'ctx>,
    len: usize,
    newline: bool,
) -> GenResult<()> {
    let cx = b.get_insert_block().expect("positioned").get_context();
    let i32_ty = cx.i32_type();
    let usize_ty = print.get_type().get_param_types()[2].into_int_type();
    b.build_call(
        print,
        &[
            i32_ty.const_int(1, false).into(),
            ptr.into(),
            usize_ty.const_int(len as u64, false).into(),
            i32_ty.const_int(u64::from(newline), false).into(),
        ],
        "",
    )
    .map_err(llvm_err)?;
    Ok(())
}

/// Writes `value` as decimal text to the buffered standard output: `i64_to_string` into a fresh `String`, its
/// bytes through `print`, then the string's buffer freed.
fn bench_print_num<'ctx>(
    cx: &'ctx Context,
    b: &Builder<'ctx>,
    module: &Module<'ctx>,
    rt: &Runtime<'ctx>,
    value: IntValue<'ctx>,
) -> GenResult<()> {
    let (i32_ty, ptr_ty) = (cx.i32_type(), cx.ptr_type(AddressSpace::default()));
    let usize_ty = rt.string_free.get_type().get_param_types()[1].into_int_type();
    let string_ty = cx.struct_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into()], false);
    let out = b.build_alloca(string_ty, "num").map_err(llvm_err)?;
    b.build_call(rt.i64_to_string, &[value.into(), out.into()], "").map_err(llvm_err)?;
    let s = b.build_load(string_ty, out, "num").map_err(llvm_err)?.into_struct_value();
    let heap_ptr = b.build_extract_value(s, 0, "raw.ptr").map_err(llvm_err)?;
    let part = |name| -> GenResult<_> {
        Ok(b.build_call(module.get_function(name).expect("String ABI"), &[out.into()], "num.part")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("String part"))
    };
    let ptr = part("carrot.sso.data")?;
    let len = part("carrot.sso.len")?;
    let cap = b.build_extract_value(s, 2, "cap").map_err(llvm_err)?;
    b.build_call(
        rt.print,
        &[i32_ty.const_int(1, false).into(), ptr.into(), len.into(), i32_ty.const_int(0, false).into()],
        "",
    )
    .map_err(llvm_err)?;
    b.build_call(rt.string_free, &[heap_ptr.into(), cap.into()], "").map_err(llvm_err)?;
    Ok(())
}

/// Prepares native entry before running the program’s static initializer.
fn prepare_main<'ctx>(
    b: &Builder<'ctx>,
    module: &Module<'ctx>,
    f: FunctionValue<'ctx>,
    statics: Option<FunctionValue<'ctx>>,
    sanitized: bool,
) -> GenResult<()> {
    let argc = f.get_nth_param(0).expect("main has argc").into_int_value();
    let argv = f.get_nth_param(1).expect("main has argv").into_pointer_value();
    prepare_process(b, module, argc, argv, sanitized)?;
    // The statics store their values before `main` runs (`spec/globals.md`, GL1).
    if let Some(init) = statics {
        b.build_call(init, &[], "").map_err(llvm_err)?;
    }
    Ok(())
}

/// Emits the runtime-owned process ABI. The first std archive member owns it exactly like the buffer and the
/// other runtime definitions. Entry shims need not know the layout or linkage of any of that private storage.
fn define_prepare_process_io<'ctx>(
    cx: &'ctx Context,
    b: &Builder<'ctx>,
    module: &Module<'ctx>,
    usize_ty: IntType<'ctx>,
    windows: bool,
) -> GenResult<()> {
    use crate::runtime_abi::PREPARE_PROCESS_IO;
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let params = PREPARE_PROCESS_IO.llvm_params(cx, usize_ty);
    let f =
        module.add_function(PREPARE_PROCESS_IO.name, cx.void_type().fn_type(&params, false), Some(Linkage::Internal));
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let argc = f.get_nth_param(0).expect("process I/O has argc").into_int_value();
    let argv = f.get_nth_param(1).expect("process I/O has argv").into_pointer_value();
    if let Some(global) = module.get_global("carrot_rt_argc") {
        b.build_store(global.as_pointer_value(), argc).map_err(llvm_err)?;
    }
    if let Some(global) = module.get_global("carrot_rt_argv") {
        b.build_store(global.as_pointer_value(), argv).map_err(llvm_err)?;
    }
    // Output is binary-safe: no newline translation (tests/README.md, assumption 10).
    let init_stdio = platform::init_stdio(cx, module, windows)?;
    b.build_call(init_stdio, &[], "").map_err(llvm_err)?;
    // A terminal gets line buffering, so interactive programs see each prompt; a pipe or file is block buffered.
    if is_browser(module) {
        // Console output is line-buffered, including after a JavaScript callback.
        if let Some(global) = module.get_global("carrot_rt_out_line_buffered") {
            b.build_store(global.as_pointer_value(), cx.bool_type().const_int(1, false)).map_err(llvm_err)?;
        }
    } else {
        let isatty = platform::isatty(cx, module, windows)?;
        let tty = b
            .build_call(isatty, &[i32_ty.const_int(1, false).into()], "isatty")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("isatty returns an int")
            .into_int_value();
        let line_buffered =
            b.build_int_compare(IntPredicate::NE, tty, i32_ty.const_zero(), "line_buffered").map_err(llvm_err)?;
        if let Some(global) = module.get_global("carrot_rt_out_line_buffered") {
            b.build_store(global.as_pointer_value(), line_buffered).map_err(llvm_err)?;
        }
        // Native and WASI libc provide an exit hook; the browser wrapper flushes explicitly.
        if let Some(flush) = module.get_function("carrot_rt_flush_locked") {
            let atexit = libc(module, "atexit", i32_ty.fn_type(&[ptr_ty.into()], false));
            b.build_call(atexit, &[flush.as_global_value().as_pointer_value().into()], "").map_err(llvm_err)?;
        }
    }
    b.build_return(None).map_err(llvm_err)?;
    Ok(())
}

/// What native entry points do before initializing statics. Profiling hooks and sanitizer-dependent stack guard
/// installation belong to this particular object, and retain their ordering after the shared I/O setup.
fn prepare_process<'ctx>(
    b: &Builder<'ctx>,
    module: &Module<'ctx>,
    argc: IntValue<'ctx>,
    argv: PointerValue<'ctx>,
    sanitized: bool,
) -> GenResult<()> {
    let cx = b.get_insert_block().expect("positioned").get_context();
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let setup = module
        .get_function(crate::runtime_abi::PREPARE_PROCESS_IO.name)
        .expect("runtime generation defines process I/O before entry lowering");
    b.build_call(setup, &[argc.into(), argv.into()], "").map_err(llvm_err)?;
    if let Some(prof_flush) = module.get_function("carrot_rt_prof_flush") {
        let atexit = libc(module, "atexit", i32_ty.fn_type(&[ptr_ty.into()], false));
        b.build_call(atexit, &[prof_flush.as_global_value().as_pointer_value().into()], "").map_err(llvm_err)?;
    }
    if let Some(cpu_stop) = module.get_function("carrot_rt_cpu_prof_stop") {
        let atexit = libc(module, "atexit", i32_ty.fn_type(&[ptr_ty.into()], false));
        b.build_call(atexit, &[cpu_stop.as_global_value().as_pointer_value().into()], "").map_err(llvm_err)?;
    }
    if let Some(cpu_start) = module.get_function("carrot_rt_cpu_prof_start") {
        b.build_call(cpu_start, &[], "").map_err(llvm_err)?;
    }
    // The stack guard installs a `SIGSEGV` handler on an alternate stack. A sanitizer runtime does the same for its
    // own reporting, so a sanitized program keeps the sanitizer's handler: replacing it can turn a sanitizer report
    // into a second fault on a stack it does not own (`spec/sanitizers.md`, SAN6).
    if !sanitized && let Some(guard) = module.get_function("carrot_rt_install_stack_guard") {
        b.build_call(guard, &[], "").map_err(llvm_err)?;
    }
    Ok(())
}

/// wasi-libc's command startup calls the argc/argv form under this ABI symbol, not a native C main.
fn process_entry_name(module: &Module<'_>) -> &'static str {
    if is_wasi(module) {
        "__main_argc_argv"
    } else if is_browser(module) {
        "carrot_browser_entry"
    } else {
        "main"
    }
}

fn is_browser(module: &Module<'_>) -> bool {
    module.get_triple().as_str().to_bytes() == b"wasm32-unknown-unknown"
}

/// The host starts a browser instance explicitly. Flush once even if the Carrot
/// entry returns through an early test protocol exit code.
fn finish_browser_entry<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, entry: FunctionValue<'ctx>) -> GenResult<()> {
    if !is_browser(module) {
        return Ok(());
    }
    entry.set_linkage(Linkage::Internal);
    let start = module.add_function("carrot_start", entry.get_type(), Some(Linkage::External));
    crate::browserrt::export(cx, start, "carrot_start");
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(start, "entry"));
    let status = b
        .build_call(
            entry,
            &[start.get_nth_param(0).expect("argc").into(), start.get_nth_param(1).expect("argv").into()],
            "status",
        )
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("entry returns a status");
    let flush = module.get_function("carrot_rt_flush_locked").expect("runtime flush exists");
    b.build_call(flush, &[], "").map_err(llvm_err)?;
    b.build_return(Some(&status)).map_err(llvm_err)?;
    Ok(())
}

fn is_android(module: &Module<'_>) -> bool {
    module.get_triple().as_str().to_string_lossy().contains("-linux-android")
}

fn is_wasi(module: &Module<'_>) -> bool {
    let triple = module.get_triple();
    let triple = triple.as_str().to_bytes();
    triple.starts_with(b"wasm32-") && (triple.ends_with(b"-wasi") || triple.ends_with(b"-wasip1"))
}

/// The libc function `name`, declared on first use.
fn libc<'ctx>(module: &Module<'ctx>, name: &str, ty: FunctionType<'ctx>) -> FunctionValue<'ctx> {
    module.get_function(name).unwrap_or_else(|| module.add_function(name, ty, Some(Linkage::External)))
}

struct Gen<'ctx, 'a> {
    cx: &'ctx Context,
    module: &'a Module<'ctx>,
    b: Builder<'ctx>,
    windows: bool,
    darwin: bool,
    android: bool,
    wasi: bool,
    browser: bool,
    /// The platform's C structure offsets and system constants (`platform.rs`).
    sys: SysLayout,
    /// Arm64 rather than x86-64, for the few places where the two differ on one operating system.
    aarch64: bool,
    usize_ty: IntType<'ctx>,
    ptr_ty: PointerType<'ctx>,
    string_ty: StructType<'ctx>,
    noreturn: Attribute,
    globals: usize,
    /// A `carrot test` build: the checking allocator records live allocations and reports leaks.
    checking: bool,
    /// A `carrot run --profile-alloc` build: the tracking allocator records every allocation event and stack.
    profile_alloc: bool,
    /// The profiling hooks, created when `profile_alloc` is enabled.
    prof_alloc: Option<FunctionValue<'ctx>>,
    prof_realloc: Option<FunctionValue<'ctx>>,
    prof_free: Option<FunctionValue<'ctx>>,
    /// The allocator functions, created before the helpers that allocate (a `String` buffer, for example).
    fn_alloc: Option<FunctionValue<'ctx>>,
    fn_free: Option<FunctionValue<'ctx>>,
    fn_realloc: Option<FunctionValue<'ctx>>,
    /// `(acquire, release)` for the spin locks that keep the shared runtime state consistent when tasks run on
    /// several threads: the output buffer and, in a test build, the live-allocation list.
    spin: Option<(FunctionValue<'ctx>, FunctionValue<'ctx>)>,
}

/// Helpers used while generating the other functions.
struct Helpers<'ctx> {
    write_all: FunctionValue<'ctx>,
    die: FunctionValue<'ctx>,
    write_u64: FunctionValue<'ctx>,
    digits: FunctionValue<'ctx>,
    alloc_string: FunctionValue<'ctx>,
    panic_start: FunctionValue<'ctx>,
    print_backtrace: FunctionValue<'ctx>,
    panic_begin: FunctionValue<'ctx>,
}

/// The helpers that exist before the allocator, which they report an out-of-memory panic through.
#[derive(Clone, Copy)]
struct BaseHelpers<'ctx> {
    write_all: FunctionValue<'ctx>,
    flush: FunctionValue<'ctx>,
    die: FunctionValue<'ctx>,
    write_u64: FunctionValue<'ctx>,
    digits: FunctionValue<'ctx>,
    panic_start: FunctionValue<'ctx>,
    print_backtrace: FunctionValue<'ctx>,
    panic_begin: FunctionValue<'ctx>,
}

impl<'ctx> BaseHelpers<'ctx> {
    fn with_alloc_string(self, alloc_string: FunctionValue<'ctx>) -> Helpers<'ctx> {
        Helpers {
            write_all: self.write_all,
            die: self.die,
            write_u64: self.write_u64,
            digits: self.digits,
            alloc_string,
            panic_start: self.panic_start,
            print_backtrace: self.print_backtrace,
            panic_begin: self.panic_begin,
        }
    }
}

impl<'ctx, 'a> Gen<'ctx, 'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        cx: &'ctx Context,
        module: &'a Module<'ctx>,
        usize_ty: IntType<'ctx>,
        string_ty: StructType<'ctx>,
        windows: bool,
        darwin: bool,
        aarch64: bool,
        checking: bool,
        profile_alloc: bool,
    ) -> Self {
        let wasi = is_wasi(module);
        let android = is_android(module);
        Gen {
            cx,
            module,
            b: cx.create_builder(),
            windows,
            darwin,
            android,
            wasi,
            browser: is_browser(module),
            sys: if wasi {
                SysLayout::wasi()
            } else if android {
                SysLayout::android(aarch64)
            } else {
                SysLayout::new(windows, darwin, aarch64)
            },
            aarch64,
            usize_ty,
            ptr_ty: cx.ptr_type(AddressSpace::default()),
            string_ty,
            noreturn: cx.create_enum_attribute(Attribute::get_named_enum_kind_id("noreturn"), 0),
            globals: 0,
            checking,
            profile_alloc,
            prof_alloc: None,
            prof_realloc: None,
            prof_free: None,
            fn_alloc: None,
            fn_free: None,
            fn_realloc: None,
            spin: None,
        }
    }

    fn single_threaded_wasm(&self) -> bool {
        self.wasi || self.browser
    }

    fn define_output_lock(&mut self) -> GenResult<()> {
        let out_lock = self.module.add_global(self.i32(), None, "carrot_rt_out_lock");
        out_lock.set_initializer(&self.i32().const_zero());
        out_lock.set_linkage(Linkage::Internal);
        self.spin = Some(self.spin_functions()?);
        Ok(())
    }

    fn define_argument_state(&mut self) -> GenResult<(PointerValue<'ctx>, PointerValue<'ctx>)> {
        // The arguments `define_main` receives, saved for `env.args()`.
        let argc_ty = self.i32();
        let argc = self.module.add_global(argc_ty, None, "carrot_rt_argc");
        argc.set_initializer(&argc_ty.const_zero());
        argc.set_linkage(Linkage::Internal);
        let argv = self.module.add_global(self.ptr_ty, None, "carrot_rt_argv");
        argv.set_initializer(&self.ptr_ty.const_null());
        argv.set_linkage(Linkage::Internal);
        define_prepare_process_io(self.cx, &self.b, self.module, self.usize_ty, self.windows)?;
        Ok((argc.as_pointer_value(), argv.as_pointer_value()))
    }

    fn generate(&mut self) -> GenResult<Runtime<'ctx>> {
        if self.checking {
            let live = self.module.add_global(self.ptr_ty, None, "carrot_rt_live");
            live.set_initializer(&self.ptr_ty.const_null());
            live.set_linkage(Linkage::Internal);
            if !self.single_threaded_wasm() {
                let lock = self.module.add_global(self.i32(), None, "carrot_rt_live_lock");
                lock.set_initializer(&self.i32().const_zero());
                lock.set_linkage(Linkage::Internal);
            }
            let count = self.module.add_global(self.i64(), None, "carrot_rt_alloc_count");
            count.set_initializer(&self.i64().const_zero());
            count.set_linkage(Linkage::Internal);
        }
        if !self.single_threaded_wasm() {
            self.define_output_lock()?;
        }
        if self.darwin {
            let lock = self.module.add_global(self.i32(), None, "carrot_rt_process_fd_lock");
            lock.set_initializer(&self.i32().const_zero());
            lock.set_linkage(Linkage::Internal);
        }
        // The bionic stack-trace APIs only exist from API 33. At our API 29 minimum,
        // keep the panic message and let Android's normal crash reporting unwind the abort.
        let h0 = self.base_helpers(!self.single_threaded_wasm() && !self.android)?;
        if self.profile_alloc {
            self.init_alloc_profiler()?;
        }
        let alloc = self.heap_alloc(&h0)?;
        let free = self.heap_free(&h0)?;
        let realloc = self.heap_realloc(&h0, alloc, free, false)?;
        let try_alloc = self.heap_alloc_fn("carrot_rt_try_alloc", &h0, true)?;
        let try_realloc = self.heap_realloc(&h0, try_alloc, free, true)?;
        self.fn_alloc = Some(alloc);
        self.fn_free = Some(free);
        self.fn_realloc = Some(realloc);
        let leak_check = if self.checking { Some(self.leak_check(&h0)?) } else { None };
        let untrack = if self.checking { Some(self.heap_untrack()?) } else { None };
        let alloc_count = if self.checking { Some(self.heap_alloc_count()?) } else { None };
        let alloc_string = self.alloc_string(&h0)?;
        let h = h0.with_alloc_string(alloc_string);
        let string_push_str = self.string_push_str(&h)?;
        let value_push = self.string_value_push(&h)?;
        let string_push_char = self.string_push_char(value_push, "carrot_rt_string_push_char")?;
        let (argc, argv) = self.define_argument_state()?;
        let argc_ty = self.i32();
        // The standard-input block buffer, shared by every read of standard input, and the last read error's
        // OS code, which the failure path of `__stdin_read` and `__stdin_read_until` reports through `__stdin_error`. The file operations keep
        // their last error code the same way, for `__file_error`.
        let in_fill = self.in_fill()?;
        let in_error = self.module.add_global(argc_ty, None, "carrot_rt_in_err");
        in_error.set_initializer(&argc_ty.const_zero());
        in_error.set_linkage(Linkage::Internal);
        let in_error_ptr = in_error.as_pointer_value();
        let file_error = self.module.add_global(argc_ty, None, "carrot_rt_file_err");
        file_error.set_initializer(&argc_ty.const_zero());
        if !self.single_threaded_wasm() {
            file_error.set_thread_local(true);
        }
        file_error.set_linkage(Linkage::Internal);
        let file_error_ptr = file_error.as_pointer_value();
        // The socket layer's per-thread results: the system code of the last failure and the address of the last
        // datagram a `recv_from` returned (`spec/io.md`, IO5).
        if !self.single_threaded_wasm() {
            let net_error = self.module.add_global(argc_ty, None, "carrot_rt_net_err");
            net_error.set_initializer(&argc_ty.const_zero());
            net_error.set_thread_local(true);
            net_error.set_linkage(Linkage::Internal);
            let net_peer = self.module.add_global(self.i64(), None, "carrot_rt_net_peer");
            net_peer.set_initializer(&self.i64().const_zero());
            net_peer.set_thread_local(true);
            net_peer.set_linkage(Linkage::Internal);
            let wsa = self.module.add_global(self.i32(), None, "carrot_rt_wsa");
            wsa.set_initializer(&self.i32().const_zero());
            wsa.set_linkage(Linkage::Internal);
            let raw_char = self.string_push_char(string_push_str, "carrot_rt_buffer_push_char")?;
            self.net_functions(string_push_str, raw_char)?;
        }
        let clock = self.clock()?;
        let udivrem128 = self.divrem128(false)?;
        let sdivrem128 = self.divrem128(true)?;
        let i128_to_string = self.int128_to_string(&h, udivrem128, true)?;
        let u128_to_string = self.int128_to_string(&h, udivrem128, false)?;
        let subprocess = if self.single_threaded_wasm() {
            None
        } else {
            let process_pipe = self.process_pipe()?;
            let process_fork = self.process_fork()?;
            Some(SubprocessRuntime {
                process_spawn: self.process_spawn(process_pipe, process_fork)?,
                process_pipe,
                process_fork,
                process_wait: self.process_wait()?,
                process_close: self.process_close()?,
                pipe_read_to_string: self.pipe_read_to_string(string_push_str)?,
                pipe_read_line: self.pipe_read_line(string_push_str)?,
                pipe_read_both: self.pipe_read_both(string_push_str)?,
                pipe_write: self.pipe_write()?,
                pipe_close: self.pipe_close()?,
                run: self.run_command()?,
            })
        };
        if self.windows {
            self.windows_fs_path()?;
        }
        Ok(Runtime {
            print: self.print(&h0)?,
            stream_write: self.module.get_function("carrot_rt_stream_write").expect("checked stream write exists"),
            flush: self.module.get_function("carrot_rt_flush_checked").expect("checked flush exists"),
            is_terminal: self.is_terminal()?,
            in_read_line: self.in_read_line(string_push_str, in_fill)?,
            in_read_to_string: self.in_read_to_string(string_push_str, in_fill)?,
            in_read: self.in_read(string_push_str, in_fill, in_error_ptr)?,
            in_read_until: self.in_read_until(string_push_str, in_fill, in_error_ptr)?,
            in_error: self.in_error(in_error_ptr)?,
            panic: self.panic(&h)?,
            panic_ctx: self.panic_ctx(&h0)?,
            panic_with_str: self.panic_with_str(&h)?,
            panic_with_int: self.panic_with_int(&h)?,
            panic_overflow: self.panic_overflow(&h)?,
            panic_bounds: self.panic_bounds(&h0)?,
            string_free: self.string_free()?,
            string_new: self.string_new()?,
            string_clone: self.string_clone(&h)?,
            string_push_str: value_push,
            alloc,
            free,
            leak_check,
            untrack,
            alloc_count,
            str_to_string: self.str_to_string(&h)?,
            i64_to_string: self.int_to_string(&h, true)?,
            i128_to_string,
            u128_to_string,
            sdivrem128,
            udivrem128,
            f64_to_string: self.f64_to_string(&h)?,
            u64_to_string: self.int_to_string(&h, false)?,
            char_to_string: self.char_to_string(&h)?,
            str_starts_with: self.str_starts_with()?,
            str_find_char: self.str_find_char()?,
            strlen: platform::strlen(self.cx, self.module, self.usize_ty),
            realloc,
            try_alloc,
            try_realloc,
            string_push_char,
            str_eq: self.str_eq()?,
            str_cmp: self.str_cmp()?,
            str_hash: self.str_hash()?,
            str_find_str: self.str_find_str()?,
            parse_i64: self.parse_int(&h, true)?,
            parse_u64: self.parse_int(&h, false)?,
            read_to_string: self.read_to_string(&h, alloc_string, string_push_str)?,
            write_file: self.write_file(&h)?,
            file_open: self.file_open(file_error_ptr)?,
            file_read: self.file_read(file_error_ptr)?,
            file_write: self.file_write(file_error_ptr)?,
            file_seek: self.file_seek(file_error_ptr)?,
            file_size: self.file_size()?,
            file_sync: self.file_sync(file_error_ptr)?,
            file_set_len: self.file_set_len(file_error_ptr)?,
            file_close: self.file_close(file_error_ptr)?,
            file_error: self.file_error(file_error_ptr)?,
            read_dir: self.read_dir(&h, false)?,
            read_dir_bytes: self.read_dir(&h, true)?,
            dir_open: self.dir_open()?,
            dir_next: self.dir_next()?,
            dir_close: self.dir_close()?,
            create_dir: self.create_dir()?,
            remove_dir: self.remove_dir()?,
            remove_file: self.remove_file()?,
            rename: self.rename()?,
            metadata: self.metadata(false)?,
            file_metadata: self.metadata(true)?,
            canonicalize: self.canonicalize(&h)?,
            args: if self.windows { self.windows_args(&h)? } else { self.args(argc, argv, alloc_string)? },
            clock,
            entropy: self.entropy(clock)?,
            sleep: self.sleep()?,
            env_list: self.env_list(alloc_string)?,
            subprocess,
            env_get: self.env_get()?,
            env_set: self.env_set()?,
            env_remove: self.env_remove()?,
            current_dir: self.current_dir()?,
            set_current_dir: self.set_current_dir()?,
            exit: self.exit()?,
        })
    }

    /// `spin_acquire(lock: *i32)` and `spin_release(lock: *i32)`: a test-and-set lock. The critical sections it
    /// guards are a few instructions long, so waiting gives up the thread's time slice instead of sleeping.
    fn spin_functions(&mut self) -> GenResult<(FunctionValue<'ctx>, FunctionValue<'ctx>)> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let void = self.cx.void_type();
        let yield_now = platform::yield_thread(self.cx, self.module, self.windows)?;
        let acquire = self.function("carrot_rt_spin_acquire", void.fn_type(&[ptr_ty.into()], false));
        let lock = Self::ptr_param(acquire, 0);
        let attempt = self.block(acquire, "attempt");
        let wait = self.block(acquire, "wait");
        let done = self.block(acquire, "done");
        self.b.build_unconditional_branch(attempt).map_err(llvm_err)?;
        self.b.position_at_end(attempt);
        let result = self
            .b
            .build_cmpxchg(
                lock,
                i32_ty.const_zero(),
                i32_ty.const_int(1, false),
                AtomicOrdering::Acquire,
                AtomicOrdering::Monotonic,
            )
            .map_err(llvm_err)?;
        let won = self.b.build_extract_value(result, 1, "won").map_err(llvm_err)?.into_int_value();
        self.b.build_conditional_branch(won, done, wait).map_err(llvm_err)?;
        self.b.position_at_end(wait);
        self.call(yield_now, &[])?;
        self.b.build_unconditional_branch(attempt).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;

        let release = self.function("carrot_rt_spin_release", void.fn_type(&[ptr_ty.into()], false));
        let store = self.b.build_store(Self::ptr_param(release, 0), i32_ty.const_zero()).map_err(llvm_err)?;
        store.set_atomic_ordering(AtomicOrdering::Release).map_err(|e| format!("LLVM builder error: {e}"))?;
        store.set_alignment(4).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok((acquire, release))
    }

    /// Takes the spin lock stored in the global `name`.
    fn lock_global(&mut self, name: &str) -> GenResult<()> {
        if self.single_threaded_wasm() {
            return Ok(());
        }
        let lock = self.module.get_global(name).expect("the lock exists").as_pointer_value();
        let (acquire, _) = self.spin.expect("the spin functions exist");
        self.call(acquire, &[lock.into()])?;
        Ok(())
    }

    /// Releases the spin lock stored in the global `name`.
    fn unlock_global(&mut self, name: &str) -> GenResult<()> {
        if self.single_threaded_wasm() {
            return Ok(());
        }
        let lock = self.module.get_global(name).expect("the lock exists").as_pointer_value();
        let (_, release) = self.spin.expect("the spin functions exist");
        self.call(release, &[lock.into()])?;
        Ok(())
    }

    fn base_helpers(&mut self, walk_stack: bool) -> GenResult<BaseHelpers<'ctx>> {
        let progress = self.write_all()?;
        // Diagnostics and best-effort prints discard the progress counter. Checked writes
        // use it so retrying after a short OS write can neither duplicate nor drop bytes.
        let basic_ty = self.i32().fn_type(&[self.i32().into(), self.ptr_ty.into(), self.usize_ty.into()], false);
        let write_all = self.function("carrot_rt_write_all", basic_ty);
        let count = self.b.build_alloca(self.usize_ty, "accepted").map_err(llvm_err)?;
        let result = self
            .call(
                progress,
                &[
                    Self::int_param(write_all, 0).into(),
                    Self::ptr_param(write_all, 1).into(),
                    Self::int_param(write_all, 2).into(),
                    count.into(),
                ],
            )?
            .expect("write status");
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        let globals = self.output_globals();
        let flush_prefix = self.flush(progress, globals)?;
        let flush = self.function("carrot_rt_flush", self.i32().fn_type(&[], false));
        let code = self.call(flush_prefix, &[self.cx.bool_type().const_zero().into()])?.expect("flush status");
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        // A panic may interrupt a writer holding the lock, so it calls the unlocked flush.
        let checked = self.function("carrot_rt_flush_checked", self.i32().fn_type(&[], false));
        self.lock_global("carrot_rt_out_lock")?;
        let code = self.call(flush, &[])?.expect("flush status");
        self.unlock_global("carrot_rt_out_lock")?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        // atexit requires an actual void(void) callback, not a cast of the checked API.
        self.function("carrot_rt_flush_locked", self.cx.void_type().fn_type(&[], false));
        self.call(checked, &[])?;
        self.b.build_return(None).map_err(llvm_err)?;
        let out_write = self.out_write(progress, flush_prefix, globals)?;
        let write_ty = self.i64().fn_type(&[self.i32().into(), self.ptr_ty.into(), self.usize_ty.into()], false);
        let write = self.function("carrot_rt_stream_write", write_ty);
        let fd = Self::int_param(write, 0);
        let args = [Self::ptr_param(write, 1).into(), Self::int_param(write, 2).into()];
        let is_out =
            self.b.build_int_compare(IntPredicate::EQ, fd, self.i32().const_int(1, false), "").map_err(llvm_err)?;
        let out = self.block(write, "stdout");
        let err = self.block(write, "stderr");
        self.b.build_conditional_branch(is_out, out, err).map_err(llvm_err)?;
        self.b.position_at_end(out);
        self.lock_global("carrot_rt_out_lock")?;
        let status = self.call(out_write, &args)?.expect("write status");
        self.unlock_global("carrot_rt_out_lock")?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        self.b.position_at_end(err);
        let accepted = self.b.build_alloca(self.usize_ty, "accepted").map_err(llvm_err)?;
        let code = self
            .call(progress, &[fd.into(), args[0], args[1], accepted.into()])?
            .expect("write status")
            .into_int_value();
        let count = self.b.build_load(self.usize_ty, accepted, "count").map_err(llvm_err)?.into_int_value();
        let result = self.stream_result(count, code)?;
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        let die = self.die(flush)?;
        let panic_begin = self.panic_begin()?;
        if !self.single_threaded_wasm() {
            self.install_stack_guard(flush, panic_begin)?;
        }
        let digits = self.digits()?;
        let write_u64 = self.write_u64(write_all, digits)?;
        let hex_digits = self.hex_digits()?;
        self.write_hex(write_all, hex_digits)?;
        let print_backtrace = self.print_backtrace(walk_stack)?;
        let panic_start = self.panic_start(write_all, write_u64, flush)?;
        Ok(BaseHelpers { write_all, flush, die, write_u64, digits, panic_start, print_backtrace, panic_begin })
    }

    /// The globals behind the standard-output buffer, created on first use.
    fn output_globals(&mut self) -> (PointerValue<'ctx>, PointerValue<'ctx>, PointerValue<'ctx>) {
        let buf_ty = self.cx.i8_type().array_type(OUT_BUF);
        let buf = self.module.get_global("carrot_rt_out_buf").unwrap_or_else(|| {
            let g = self.module.add_global(buf_ty, None, "carrot_rt_out_buf");
            g.set_initializer(&buf_ty.const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        let len = self.module.get_global("carrot_rt_out_len").unwrap_or_else(|| {
            let g = self.module.add_global(self.usize_ty, None, "carrot_rt_out_len");
            g.set_initializer(&self.usize_ty.const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        let line = self.module.get_global("carrot_rt_out_line_buffered").unwrap_or_else(|| {
            let g = self.module.add_global(self.cx.bool_type(), None, "carrot_rt_out_line_buffered");
            g.set_initializer(&self.cx.bool_type().const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        (buf.as_pointer_value(), len.as_pointer_value(), line.as_pointer_value())
    }

    // ----- small helpers ---------------------------------------------------------------

    fn i8(&self) -> IntType<'ctx> {
        self.cx.i8_type()
    }

    fn i32(&self) -> IntType<'ctx> {
        self.cx.i32_type()
    }

    fn i64(&self) -> IntType<'ctx> {
        self.cx.i64_type()
    }

    /// Adds an internal function and positions the builder at its `entry` block.
    fn function(&self, name: &str, ty: FunctionType<'ctx>) -> FunctionValue<'ctx> {
        let f = self.module.add_function(name, ty, Some(Linkage::Internal));
        self.b.position_at_end(self.cx.append_basic_block(f, "entry"));
        f
    }

    fn block(&self, f: FunctionValue<'ctx>, name: &str) -> BasicBlock<'ctx> {
        self.cx.append_basic_block(f, name)
    }

    fn int_param(f: FunctionValue<'ctx>, i: u32) -> IntValue<'ctx> {
        f.get_nth_param(i).expect("parameter count matches the signature").into_int_value()
    }

    fn ptr_param(f: FunctionValue<'ctx>, i: u32) -> PointerValue<'ctx> {
        f.get_nth_param(i).expect("parameter count matches the signature").into_pointer_value()
    }

    fn call(
        &self,
        f: FunctionValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        Ok(self.b.build_call(f, args, "").map_err(llvm_err)?.try_as_basic_value().basic())
    }

    /// A call to libc's `malloc` or `realloc`. LLVM knows these as allocators and may delete an allocation whose only
    /// uses are a null check and a `free`, which folds the null check away: a refused request would then look like a
    /// success and an infallible allocation would not panic (`spec/allocators.md`, AL11). The result is passed to
    /// [`Gen::escape_pointer`], so the allocation is kept.
    fn call_libc_alloc(
        &self,
        f: FunctionValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let site = self.b.build_call(f, args, "").map_err(llvm_err)?;
        let p = site.try_as_basic_value().basic().expect("malloc and realloc return a pointer").into_pointer_value();
        self.escape_pointer(p)?;
        Ok(Some(p.into()))
    }

    /// Hands `p` to an empty inline assembly block that may read and write memory. LLVM cannot see what the block does
    /// with the pointer, so it keeps the code that produced `p` and the null check on it.
    fn escape_pointer(&self, p: PointerValue<'ctx>) -> GenResult<()> {
        if self.single_threaded_wasm() {
            // WebAssembly does not support the native empty inline-asm barrier. A volatile write
            // keeps the allocation and its failure check observable without reading the allocation
            // or importing another host symbol. The private sink is never read.
            let sink = self.module.get_global("carrot_rt_alloc_escape").unwrap_or_else(|| {
                let slot = self.module.add_global(self.ptr_ty, None, "carrot_rt_alloc_escape");
                slot.set_linkage(Linkage::Internal);
                slot.set_initializer(&self.ptr_ty.const_null());
                slot
            });
            self.b
                .build_store(sink.as_pointer_value(), p)
                .map_err(llvm_err)?
                .set_volatile(true)
                .map_err(|e| format!("LLVM builder error: {e}"))?;
            return Ok(());
        }
        let ty = self.cx.void_type().fn_type(&[self.ptr_ty.into()], false);
        let asm = self.cx.create_inline_asm(ty, String::new(), "r,~{memory}".to_string(), true, false, None, false);
        self.b.build_indirect_call(ty, asm, &[p.into()], "").map_err(llvm_err)?;
        Ok(())
    }

    /// `ptr + offset` bytes.
    fn offset(&self, ptr: PointerValue<'ctx>, offset: IntValue<'ctx>) -> GenResult<PointerValue<'ctx>> {
        unsafe { self.b.build_in_bounds_gep(self.i8(), ptr, &[offset], "") }.map_err(llvm_err)
    }

    /// `end - start` in bytes, as a `usize`.
    fn distance(&self, start: PointerValue<'ctx>, end: PointerValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let s = self.b.build_ptr_to_int(start, self.usize_ty, "").map_err(llvm_err)?;
        let e = self.b.build_ptr_to_int(end, self.usize_ty, "").map_err(llvm_err)?;
        self.b.build_int_sub(e, s, "").map_err(llvm_err)
    }

    /// The address of the platform's thread-local `errno`.
    fn errno_ptr(&mut self) -> GenResult<PointerValue<'ctx>> {
        let symbol = if self.darwin {
            "__error"
        } else if self.android {
            "__errno"
        } else {
            "__errno_location"
        };
        let getter = libc(self.module, symbol, self.ptr_ty.fn_type(&[], false));
        Ok(self.call(getter, &[])?.expect("the errno accessor returns a pointer").into_pointer_value())
    }

    /// The operating system error code of the call that just failed, as an `i32` (`spec/errors.md`, ERR11).
    ///
    /// On Unix it is `errno`. On Windows it is the Win32 code: `GetLastError` for a Win32 call, and
    /// `_doserrno` for a CRT call, whose `errno` value is only the CRT's own classification. A failure that
    /// sets neither reports `ERROR_GEN_FAILURE`, and one that leaves `errno` zero reports `EIO`, so a nonzero
    /// code always means a failure.
    fn last_error(&mut self, from_crt: bool) -> GenResult<IntValue<'ctx>> {
        let i32_ty = self.i32();
        let zero = i32_ty.const_zero();
        if self.windows {
            let fallback = i32_ty.const_int(u64::from(ERROR_GEN_FAILURE), false);
            // `_get_doserrno` writes an `unsigned long`, which is 32 bits on Windows.
            let slot = self.b.build_alloca(i32_ty, "dos.errno").map_err(llvm_err)?;
            let getter = libc(self.module, "_get_doserrno", i32_ty.fn_type(&[self.ptr_ty.into()], false));
            self.call(getter, &[slot.into()])?;
            let dos = self.b.build_load(i32_ty, slot, "dos.errno").map_err(llvm_err)?.into_int_value();
            let get_last = libc(self.module, "GetLastError", i32_ty.fn_type(&[], false));
            let last = self.call(get_last, &[])?.expect("GetLastError returns a code").into_int_value();
            let base = if from_crt {
                let unset = self.b.build_int_compare(IntPredicate::EQ, dos, zero, "no.dos").map_err(llvm_err)?;
                self.b.build_select(unset, last, dos, "crt.error").map_err(llvm_err)?.into_int_value()
            } else {
                last
            };
            let unset = self.b.build_int_compare(IntPredicate::EQ, base, zero, "no.error").map_err(llvm_err)?;
            Ok(self.b.build_select(unset, fallback, base, "os.error").map_err(llvm_err)?.into_int_value())
        } else {
            let at = self.errno_ptr()?;
            let code = self.b.build_load(i32_ty, at, "errno").map_err(llvm_err)?.into_int_value();
            let unset = self.b.build_int_compare(IntPredicate::EQ, code, zero, "no.errno").map_err(llvm_err)?;
            let eio = i32_ty.const_int(if self.wasi { 29 } else { libc::EIO as u64 }, false);
            Ok(self.b.build_select(unset, eio, code, "os.error").map_err(llvm_err)?.into_int_value())
        }
    }

    /// Read a Win32 failure before freeing any arguments. Ignore the CRT's possibly unrelated doserrno.
    fn last_win32_error(&self) -> GenResult<IntValue<'ctx>> {
        let i32_ty = self.i32();
        let get_last = libc(self.module, "GetLastError", i32_ty.fn_type(&[], false));
        let last = self.call(get_last, &[])?.expect("GetLastError returns a code").into_int_value();
        let zero = self.b.build_int_compare(IntPredicate::EQ, last, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let fallback = i32_ty.const_int(u64::from(ERROR_GEN_FAILURE), false);
        Ok(self.b.build_select(zero, fallback, last, "win32.error").map_err(llvm_err)?.into_int_value())
    }

    /// A stack buffer of `n` bytes; call it in the `entry` block only.
    fn buffer(&self, n: u32) -> GenResult<PointerValue<'ctx>> {
        self.b.build_alloca(self.i8().array_type(n), "buf").map_err(llvm_err)
    }

    /// A private constant global holding `bytes`.
    fn bytes(&mut self, bytes: &[u8]) -> PointerValue<'ctx> {
        let data = self.cx.const_string(bytes, false);
        let global = self.module.add_global(data.get_type(), None, &format!("rt.str.{}", self.globals));
        self.globals += 1;
        global.set_initializer(&data);
        global.set_constant(true);
        global.set_linkage(Linkage::Private);
        global.set_unnamed_addr(true);
        global.as_pointer_value()
    }

    /// Writes the constant `bytes` to `fd`.
    fn write_const(&mut self, h_write_all: FunctionValue<'ctx>, fd: u64, bytes: &[u8]) -> GenResult<()> {
        let ptr = self.bytes(bytes);
        let fd = self.i32().const_int(fd, false);
        let len = self.usize_ty.const_int(bytes.len() as u64, false);
        self.call(h_write_all, &[fd.into(), ptr.into(), len.into()])?;
        Ok(())
    }

    fn mark_noreturn(&self, f: FunctionValue<'ctx>) {
        f.add_attribute(AttributeLoc::Function, self.noreturn);
    }

    // ----- output ----------------------------------------------------------------------

    /// Signed count returned by the private byte writer. Like POSIX Write, a nonzero
    /// accepted prefix takes precedence over a later error. No progress + failure is
    /// encoded as the negative OS code, not as a spurious successful zero-byte write.
    fn stream_result(&self, count: IntValue<'ctx>, code: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let n = self.b.build_int_z_extend_or_bit_cast(count, self.i64(), "accepted").map_err(llvm_err)?;
        let failed = self.b.build_int_z_extend(code, self.i64(), "error.code").map_err(llvm_err)?;
        let error = self.b.build_int_neg(failed, "negative.error").map_err(llvm_err)?;
        let progress = self.b.build_int_compare(IntPredicate::NE, n, self.i64().const_zero(), "").map_err(llvm_err)?;
        Ok(self.b.build_select(progress, n, error, "result").map_err(llvm_err)?.into_int_value())
    }

    /// `write_all(fd: i32, ptr, len: usize)`: writes all bytes, in chunks of at most 1 GiB; stops on an error.
    fn write_all(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        if !self.single_threaded_wasm() {
            return platform::native_stream_writer(self.cx, self.module, self.windows, self.darwin, self.android);
        }
        let write = platform::write(self.cx, self.module, usize_ty, self.windows)?;
        let f = self.function(
            "carrot_rt_write_progress",
            i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let accepted = Self::ptr_param(f, 3);
        self.b.build_store(accepted, usize_ty.const_zero()).map_err(llvm_err)?;
        let (fd, ptr0, len0) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let entry = self.b.get_insert_block().expect("positioned");
        let lp = self.block(f, "loop");
        let body = self.block(f, "body");
        let next = self.block(f, "next");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let ptr = self.b.build_phi(ptr_ty, "ptr").map_err(llvm_err)?;
        let len = self.b.build_phi(usize_ty, "len").map_err(llvm_err)?;
        let len_v = len.as_basic_value().into_int_value();
        let ptr_v = ptr.as_basic_value().into_pointer_value();
        let empty = self.b.build_int_compare(IntPredicate::EQ, len_v, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, body).map_err(llvm_err)?;

        self.b.position_at_end(body);
        let max = usize_ty.const_int(0x4000_0000, false);
        let big = self.b.build_int_compare(IntPredicate::UGT, len_v, max, "").map_err(llvm_err)?;
        let chunk = self.b.build_select(big, max, len_v, "chunk").map_err(llvm_err)?.into_int_value();
        let written = self
            .call(write, &[fd.into(), ptr_v.into(), chunk.into()])?
            .expect("write returns ssize_t")
            .into_int_value();
        let failed =
            self.b.build_int_compare(IntPredicate::SLE, written, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let error = self.block(f, "error");
        self.b.build_conditional_branch(failed, error, next).map_err(llvm_err)?;

        self.b.position_at_end(next);
        let ptr2 = self.offset(ptr_v, written)?;
        let len2 = self.b.build_int_sub(len_v, written, "").map_err(llvm_err)?;
        let used = self.b.build_int_sub(len0, len2, "accepted").map_err(llvm_err)?;
        self.b.build_store(accepted, used).map_err(llvm_err)?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        ptr.add_incoming(&[(&ptr0, entry), (&ptr2, next)]);
        len.add_incoming(&[(&len0, entry), (&len2, next)]);

        self.b.position_at_end(error);
        let code = if self.browser { i32_ty.const_int(5, false) } else { self.last_error(true)? };
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `flush()`: writes the standard-output buffer to fd 1 and empties it. Called by `atexit`, `process.exit`,
    /// the panic path, and the stack-overflow handler.
    fn flush(
        &mut self,
        write_all: FunctionValue<'ctx>,
        globals: (PointerValue<'ctx>, PointerValue<'ctx>, PointerValue<'ctx>),
    ) -> GenResult<FunctionValue<'ctx>> {
        let (buf, len_global, _line) = globals;
        let (i32_ty, usize_ty) = (self.i32(), self.usize_ty);
        // A capacity-triggered flush can cut the UTF-8 bytes of one Unicode scalar.
        // On Windows retain its trailing bytes until the next chunk supplies the rest.
        // A user flush is final and must not hide an invalid/incomplete console write.
        let f = self.function("carrot_rt_flush_prefix", i32_ty.fn_type(&[self.cx.bool_type().into()], false));
        let len = self.b.build_load(usize_ty, len_global, "len").map_err(llvm_err)?.into_int_value();
        let to_write = if self.windows {
            let prefix = self.module.get_function("carrot_rt_utf8_prefix").expect("Windows output backend");
            let cut = self.call(prefix, &[buf.into(), len.into()])?.expect("UTF-8 prefix length");
            self.b.build_select(Self::int_param(f, 0), cut, len.into(), "prefix").map_err(llvm_err)?.into_int_value()
        } else {
            len
        };
        let accepted = self.b.build_alloca(usize_ty, "accepted").map_err(llvm_err)?;
        let code = self
            .call(write_all, &[i32_ty.const_int(1, false).into(), buf.into(), to_write.into(), accepted.into()])?
            .expect("write status")
            .into_int_value();
        let consumed = self.b.build_load(usize_ty, accepted, "consumed").map_err(llvm_err)?.into_int_value();
        let keep = self.b.build_int_sub(len, consumed, "keep").map_err(llvm_err)?;
        let src = self.offset(buf, consumed)?;
        self.b.build_memmove(buf, 1, src, 1, keep).map_err(llvm_err)?;
        self.b.build_store(len_global, keep).map_err(llvm_err)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `out_write(ptr, len: usize)`: appends to the standard-output buffer, flushing it when it is full. Data at least
    /// as large as the buffer is written from where it is, once the buffered bytes before it are out.
    fn out_write(
        &mut self,
        write_all: FunctionValue<'ctx>,
        flush: FunctionValue<'ctx>,
        globals: (PointerValue<'ctx>, PointerValue<'ctx>, PointerValue<'ctx>),
    ) -> GenResult<FunctionValue<'ctx>> {
        let (buf, len_global, _line) = globals;
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let ty = self.i64().fn_type(&[ptr_ty.into(), usize_ty.into()], false);
        let f = self.function("carrot_rt_out_write", ty);
        let entry = self.b.get_insert_block().expect("positioned");
        let consumed_slot = self.b.build_alloca(usize_ty, "consumed").map_err(llvm_err)?;
        let capacity = usize_ty.const_int(u64::from(OUT_BUF), false);
        let lp = self.block(f, "loop");
        let check = self.block(f, "check");
        let small = self.block(f, "small");
        let large = self.block(f, "large");
        let drain = self.block(f, "drain");
        let drained = self.block(f, "drained");
        let direct = self.block(f, "direct");
        let copy = self.block(f, "copy");
        let full = self.block(f, "full");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let ptr = self.b.build_phi(ptr_ty, "ptr").map_err(llvm_err)?;
        let len = self.b.build_phi(usize_ty, "len").map_err(llvm_err)?;
        let ptr_v = ptr.as_basic_value().into_pointer_value();
        let len_v = len.as_basic_value().into_int_value();
        let empty = self.b.build_int_compare(IntPredicate::EQ, len_v, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, check).map_err(llvm_err)?;

        self.b.position_at_end(check);
        let old = self.b.build_load(usize_ty, len_global, "old_len").map_err(llvm_err)?.into_int_value();
        let is_large = self.b.build_int_compare(IntPredicate::UGE, len_v, capacity, "").map_err(llvm_err)?;
        let is_large = if self.darwin {
            let mode = self.module.add_global(self.cx.bool_type(), None, "carrot_rt_out_direct");
            mode.set_initializer(&self.cx.bool_type().const_zero());
            mode.set_linkage(Linkage::Internal);
            let direct = self.b.build_load(self.cx.bool_type(), mode.as_pointer_value(), "direct").map_err(llvm_err)?;
            self.b.build_or(is_large, direct.into_int_value(), "").map_err(llvm_err)?
        } else {
            is_large
        };
        self.b.build_conditional_branch(is_large, large, small).map_err(llvm_err)?;

        self.b.position_at_end(small);
        let is_full = self.b.build_int_compare(IntPredicate::EQ, old, capacity, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_full, full, copy).map_err(llvm_err)?;

        // The code of a failed physical write, and how much of `len` was not accepted.
        let failed = self.block(f, "failed");
        self.b.position_at_end(failed);
        let code_phi = self.b.build_phi(self.i32(), "code").map_err(llvm_err)?;
        let left_phi = self.b.build_phi(usize_ty, "left").map_err(llvm_err)?;
        let left = left_phi.as_basic_value().into_int_value();
        let accepted = self.b.build_int_sub(Self::int_param(f, 1), left, "accepted").map_err(llvm_err)?;
        let result = self.stream_result(accepted, code_phi.as_basic_value().into_int_value())?;
        self.b.build_return(Some(&result)).map_err(llvm_err)?;

        self.b.position_at_end(full);
        let keep_partial = self.cx.bool_type().const_all_ones();
        let code = self.call(flush, &[keep_partial.into()])?.expect("flush status").into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, code, self.i32().const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, lp, failed).map_err(llvm_err)?;
        code_phi.add_incoming(&[(&code, full)]);
        left_phi.add_incoming(&[(&len_v, full)]);

        self.b.position_at_end(large);
        let is_empty = self.b.build_int_compare(IntPredicate::EQ, old, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_empty, direct, drain).map_err(llvm_err)?;

        self.b.position_at_end(drain);
        let code = self.call(flush, &[keep_partial.into()])?.expect("flush status").into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, code, self.i32().const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, drained, failed).map_err(llvm_err)?;
        code_phi.add_incoming(&[(&code, drain)]);
        left_phi.add_incoming(&[(&len_v, drain)]);

        // On Windows the flush keeps the first bytes of a cut UTF-8 scalar. The data completes it in the buffer.
        self.b.position_at_end(drained);
        let kept = self.b.build_load(usize_ty, len_global, "kept").map_err(llvm_err)?.into_int_value();
        let is_empty = self.b.build_int_compare(IntPredicate::EQ, kept, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_empty, direct, copy).map_err(llvm_err)?;

        // For the same reason a scalar cut at the end of the data is left for the buffer.
        self.b.position_at_end(direct);
        let whole = if self.windows {
            let prefix = self.module.get_function("carrot_rt_utf8_prefix").expect("Windows output backend");
            self.call(prefix, &[ptr_v.into(), len_v.into()])?.expect("UTF-8 prefix length").into_int_value()
        } else {
            len_v
        };
        let stdout = self.i32().const_int(1, false);
        let code = self
            .call(write_all, &[stdout.into(), ptr_v.into(), whole.into(), consumed_slot.into()])?
            .expect("write status")
            .into_int_value();
        let consumed = self.b.build_load(usize_ty, consumed_slot, "consumed").map_err(llvm_err)?.into_int_value();
        let direct_ptr = self.offset(ptr_v, consumed)?;
        let direct_len = self.b.build_int_sub(len_v, consumed, "").map_err(llvm_err)?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, code, self.i32().const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, lp, failed).map_err(llvm_err)?;
        code_phi.add_incoming(&[(&code, direct)]);
        left_phi.add_incoming(&[(&direct_len, direct)]);

        self.b.position_at_end(copy);
        let old = self.b.build_load(usize_ty, len_global, "old_len").map_err(llvm_err)?.into_int_value();
        let space = self.b.build_int_sub(capacity, old, "").map_err(llvm_err)?;
        let take_less = self.b.build_int_compare(IntPredicate::ULT, space, len_v, "").map_err(llvm_err)?;
        let space_bv: BasicValueEnum<'ctx> = space.into();
        let len_bv: BasicValueEnum<'ctx> = len_v.into();
        let take = self.b.build_select(take_less, space_bv, len_bv, "take").map_err(llvm_err)?.into_int_value();
        let dst = self.offset(buf, old)?;
        self.b.build_memcpy(dst, 1, ptr_v, 1, take).map_err(|e| format!("LLVM builder error: {e}"))?;
        let new_len = self.b.build_int_add(old, take, "").map_err(llvm_err)?;
        self.b.build_store(len_global, new_len).map_err(llvm_err)?;
        let next_ptr = self.offset(ptr_v, take)?;
        let next_len = self.b.build_int_sub(len_v, take, "").map_err(llvm_err)?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        ptr.add_incoming(&[(&Self::ptr_param(f, 0), entry), (&next_ptr, copy), (&ptr_v, full), (&direct_ptr, direct)]);
        len.add_incoming(&[(&Self::int_param(f, 1), entry), (&next_len, copy), (&len_v, full), (&direct_len, direct)]);

        self.b.position_at_end(done);
        let count =
            self.b.build_int_z_extend_or_bit_cast(Self::int_param(f, 1), self.i64(), "count").map_err(llvm_err)?;
        self.b.build_return(Some(&count)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `print(fd: i32, ptr, len: usize, newline: i32)`: standard output goes through the buffer (and is flushed
    /// after a newline when the output is a terminal); standard error is written directly.
    fn print(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let void = self.cx.void_type();
        let ty = void.fn_type(&[i32_ty.into(), ptr_ty.into(), usize_ty.into(), i32_ty.into()], false);
        let f = self.function("carrot_rt_print", ty);
        let fd = Self::int_param(f, 0);
        let out_write = self.module.get_function("carrot_rt_out_write").expect("out_write exists");
        let stdout = self.block(f, "stdout");
        let stderr = self.block(f, "stderr");
        let done = self.block(f, "done");
        let is_stdout =
            self.b.build_int_compare(IntPredicate::EQ, fd, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_stdout, stdout, stderr).map_err(llvm_err)?;

        // The buffer is shared by every thread that prints, so a write holds the output lock until its text and
        // newline are in the buffer (and flushed, on a terminal).
        let unlock = self.block(f, "stdout.unlock");
        self.b.position_at_end(stdout);
        self.lock_global("carrot_rt_out_lock")?;
        self.call(out_write, &[Self::ptr_param(f, 1).into(), Self::int_param(f, 2).into()])?;
        let out_nl = self.block(f, "stdout.newline");
        let out_flush = self.block(f, "stdout.flush");
        let nl = self
            .b
            .build_int_compare(IntPredicate::NE, Self::int_param(f, 3), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(nl, out_nl, unlock).map_err(llvm_err)?;
        self.b.position_at_end(out_nl);
        let nl_ptr = self.bytes(b"\n");
        self.call(out_write, &[nl_ptr.into(), usize_ty.const_int(1, false).into()])?;
        let (_, _, line_global) = self.output_globals();
        let line = self.b.build_load(self.cx.bool_type(), line_global, "line").map_err(llvm_err)?.into_int_value();
        self.b.build_conditional_branch(line, out_flush, unlock).map_err(llvm_err)?;
        self.b.position_at_end(out_flush);
        self.call(h.flush, &[])?;
        self.b.build_unconditional_branch(unlock).map_err(llvm_err)?;
        self.b.position_at_end(unlock);
        self.unlock_global("carrot_rt_out_lock")?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(stderr);
        self.call(h.write_all, &[fd.into(), Self::ptr_param(f, 1).into(), Self::int_param(f, 2).into()])?;
        let err_nl = self.block(f, "stderr.newline");
        let nl = self
            .b
            .build_int_compare(IntPredicate::NE, Self::int_param(f, 3), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(nl, err_nl, done).map_err(llvm_err)?;
        self.b.position_at_end(err_nl);
        let nl_ptr = self.bytes(b"\n");
        self.call(h.write_all, &[fd.into(), nl_ptr.into(), usize_ty.const_int(1, false).into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// The globals behind the standard-input buffer, created on first use: the block, the next byte, and the
    /// number of bytes the block holds.
    fn in_globals(&mut self) -> (PointerValue<'ctx>, PointerValue<'ctx>, PointerValue<'ctx>) {
        let buf_ty = self.cx.i8_type().array_type(IN_BUF);
        let buf = self.module.get_global("carrot_rt_in_buf").unwrap_or_else(|| {
            let g = self.module.add_global(buf_ty, None, "carrot_rt_in_buf");
            g.set_initializer(&buf_ty.const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        let pos = self.module.get_global("carrot_rt_in_pos").unwrap_or_else(|| {
            let g = self.module.add_global(self.usize_ty, None, "carrot_rt_in_pos");
            g.set_initializer(&self.usize_ty.const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        let len = self.module.get_global("carrot_rt_in_len").unwrap_or_else(|| {
            let g = self.module.add_global(self.usize_ty, None, "carrot_rt_in_len");
            g.set_initializer(&self.usize_ty.const_zero());
            g.set_linkage(Linkage::Internal);
            g
        });
        (buf.as_pointer_value(), pos.as_pointer_value(), len.as_pointer_value())
    }

    /// `is_terminal(fd: i32) -> i1`: whether the descriptor is a terminal.
    fn is_terminal(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let bool_ty = self.cx.bool_type();
        let f = self.function("carrot_rt_is_terminal", bool_ty.fn_type(&[i32_ty.into()], false));
        if self.browser {
            self.b.build_return(Some(&bool_ty.const_zero())).map_err(llvm_err)?;
            return Ok(f);
        }
        let isatty = platform::isatty(self.cx, self.module, self.windows)?;
        let r = self.call(isatty, &[Self::int_param(f, 0).into()])?.expect("isatty returns an int").into_int_value();
        let tty = self.b.build_int_compare(IntPredicate::NE, r, i32_ty.const_zero(), "tty").map_err(llvm_err)?;
        self.b.build_return(Some(&tty)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_fill(err: *i32) -> i32`: makes the input block hold at least one byte. 1 means data, 0 the end of
    /// input, and -1 a read error, whose OS code is stored in `err`.
    fn in_fill(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (buf, pos, len) = self.in_globals();
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let f = self.function("carrot_rt_in_fill", i32_ty.fn_type(&[ptr_ty.into()], false));
        if self.browser {
            // Console execution has no writable terminal or stdin stream.
            self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
            return Ok(f);
        }
        let err = Self::ptr_param(f, 0);
        let have = self.block(f, "have");
        let read = self.block(f, "read");
        let got = self.block(f, "got");
        let none = self.block(f, "none");
        let eof = self.block(f, "eof");
        let failed = self.block(f, "failed");
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let ready = self.b.build_int_compare(IntPredicate::ULT, pos_v, len_v, "ready").map_err(llvm_err)?;
        self.b.build_conditional_branch(ready, have, read).map_err(llvm_err)?;

        self.b.position_at_end(have);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;

        self.b.position_at_end(read);
        let read_fn = platform::read(self.cx, self.module, usize_ty, self.windows)?;
        let count = usize_ty.const_int(u64::from(IN_BUF), false);
        let n = self
            .b
            .build_call(read_fn, &[i32_ty.const_zero().into(), buf.into(), count.into()], "n")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("read returns a count")
            .into_int_value();
        let positive = self.b.build_int_compare(IntPredicate::SGT, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let empty = self.b.build_int_compare(IntPredicate::EQ, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(positive, got, none).map_err(llvm_err)?;

        self.b.position_at_end(got);
        self.b.build_store(pos, usize_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_store(len, n).map_err(llvm_err)?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;

        self.b.position_at_end(none);
        self.b.build_conditional_branch(empty, eof, failed).map_err(llvm_err)?;
        self.b.position_at_end(eof);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        let code = self.last_error(true)?;
        self.b.build_store(err, code).map_err(llvm_err)?;
        self.b.build_return(Some(&i32_ty.const_int(0xFFFF_FFFF, false))).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_read(out: *List<u8>, max) -> isize`: makes the block hold at least one byte, then appends up to `max` of
    /// its bytes to `out` with one copy (`string_push_str` grows the list first, since a `List<u8>` has a
    /// `String`'s layout). 0 is the end of the input and -1 a read error, whose OS code `fill` stored in `in_error`.
    fn in_read(
        &mut self,
        push: FunctionValue<'ctx>,
        fill: FunctionValue<'ctx>,
        in_error: PointerValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (buf, pos, len) = self.in_globals();
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let f = self.function("carrot_rt_in_read", usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let (out, max) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let ok = self.block(f, "ok");
        let end = self.block(f, "end");
        let error = self.block(f, "error");
        let check = self.block(f, "check");
        let r = self.call(fill, &[in_error.into()])?.expect("fill returns a status").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "failed").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, error, check).map_err(llvm_err)?;
        self.b.position_at_end(check);
        let ended = self.b.build_int_compare(IntPredicate::EQ, r, i32_ty.const_zero(), "ended").map_err(llvm_err)?;
        self.b.build_conditional_branch(ended, end, ok).map_err(llvm_err)?;

        self.b.position_at_end(ok);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let avail = self.b.build_int_sub(len_v, pos_v, "avail").map_err(llvm_err)?;
        let less = self.b.build_int_compare(IntPredicate::ULT, max, avail, "less").map_err(llvm_err)?;
        let n = self.b.build_select(less, max, avail, "n").map_err(llvm_err)?.into_int_value();
        let src = self.offset(buf, pos_v)?;
        self.call(push, &[out.into(), src.into(), n.into()])?;
        let next = self.b.build_int_add(pos_v, n, "next").map_err(llvm_err)?;
        self.b.build_store(pos, next).map_err(llvm_err)?;
        self.b.build_return(Some(&n)).map_err(llvm_err)?;

        self.b.position_at_end(end);
        self.b.build_return(Some(&usize_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(error);
        self.b.build_return(Some(&usize_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_read_until(delim: i8, out: *List<u8>) -> isize`: appends standard input to `out` up to and including the
    /// first `delim`, or up to the end of the input. Each block is searched with `memchr` and its bytes up to the
    /// match (or all of them) are appended with one copy. Returns the count, or -1 on a read error, whose OS code
    /// `fill` stored in `in_error`; the bytes appended before the error stay in `out`.
    fn in_read_until(
        &mut self,
        push: FunctionValue<'ctx>,
        fill: FunctionValue<'ctx>,
        in_error: PointerValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (buf, pos, len) = self.in_globals();
        let (i32_ty, usize_ty, ptr_ty, i8_ty) = (self.i32(), self.usize_ty, self.ptr_ty, self.i8());
        let f = self.function("carrot_rt_in_read_until", usize_ty.fn_type(&[i8_ty.into(), ptr_ty.into()], false));
        let (delim, out) = (Self::int_param(f, 0), Self::ptr_param(f, 1));
        let memchr =
            libc(self.module, "memchr", ptr_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), usize_ty.into()], false));
        let total = self.b.build_alloca(usize_ty, "total").map_err(llvm_err)?;
        self.b.build_store(total, usize_ty.const_zero()).map_err(llvm_err)?;
        let lp = self.block(f, "loop");
        let check = self.block(f, "check");
        let scan = self.block(f, "scan");
        let end = self.block(f, "end");
        let error = self.block(f, "error");
        let found = self.block(f, "found");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let r = self.call(fill, &[in_error.into()])?.expect("fill returns a status").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "failed").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, error, check).map_err(llvm_err)?;
        self.b.position_at_end(check);
        let ended = self.b.build_int_compare(IntPredicate::EQ, r, i32_ty.const_zero(), "ended").map_err(llvm_err)?;
        self.b.build_conditional_branch(ended, end, scan).map_err(llvm_err)?;

        self.b.position_at_end(scan);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let avail = self.b.build_int_sub(len_v, pos_v, "avail").map_err(llvm_err)?;
        let src = self.offset(buf, pos_v)?;
        let byte = self.b.build_int_z_extend(delim, i32_ty, "delim").map_err(llvm_err)?;
        let hit = self
            .call(memchr, &[src.into(), byte.into(), avail.into()])?
            .expect("memchr returns a pointer")
            .into_pointer_value();
        let missed = self.b.build_is_null(hit, "missed").map_err(llvm_err)?;
        let hit_at = self.b.build_ptr_to_int(hit, usize_ty, "hit").map_err(llvm_err)?;
        let src_at = self.b.build_ptr_to_int(src, usize_ty, "src").map_err(llvm_err)?;
        let before = self.b.build_int_sub(hit_at, src_at, "before").map_err(llvm_err)?;
        let through = self.b.build_int_add(before, usize_ty.const_int(1, false), "through").map_err(llvm_err)?;
        let n = self.b.build_select(missed, avail, through, "n").map_err(llvm_err)?.into_int_value();
        self.call(push, &[out.into(), src.into(), n.into()])?;
        let next = self.b.build_int_add(pos_v, n, "next").map_err(llvm_err)?;
        self.b.build_store(pos, next).map_err(llvm_err)?;
        let sum = self.b.build_load(usize_ty, total, "sum").map_err(llvm_err)?.into_int_value();
        let sum = self.b.build_int_add(sum, n, "sum").map_err(llvm_err)?;
        self.b.build_store(total, sum).map_err(llvm_err)?;
        self.b.build_conditional_branch(missed, lp, found).map_err(llvm_err)?;

        self.b.position_at_end(found);
        self.b.build_return(Some(&sum)).map_err(llvm_err)?;
        self.b.position_at_end(end);
        let sum = self.b.build_load(usize_ty, total, "sum").map_err(llvm_err)?.into_int_value();
        self.b.build_return(Some(&sum)).map_err(llvm_err)?;
        self.b.position_at_end(error);
        self.b.build_return(Some(&usize_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_error() -> i32`: the OS code of the last standard-input read error.
    fn in_error(&mut self, global: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let f = self.function("carrot_rt_in_error", i32_ty.fn_type(&[], false));
        let code = self.b.build_load(i32_ty, global, "in.error").map_err(llvm_err)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_read_line(out: *String, err: *i32) -> i32`: appends one line of standard input to `out`, without its
    /// newline (and without the `\r` of a `\r\n` pair). 0 is a line (the last one may be unterminated), 1 is the
    /// end of input with nothing read, and -1 is a read error, whose OS code is stored in `err`.
    fn in_read_line(&mut self, push: FunctionValue<'ctx>, fill: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (buf, pos, len) = self.in_globals();
        let (i32_ty, usize_ty, ptr_ty, i8_ty) = (self.i32(), self.usize_ty, self.ptr_ty, self.i8());
        let f = self.function("carrot_rt_in_read_line", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let out = Self::ptr_param(f, 0);
        let err = Self::ptr_param(f, 1);
        let start_slot = self.b.build_alloca(usize_ty, "start").map_err(llvm_err)?;
        let scan_slot = self.b.build_alloca(usize_ty, "scan").map_err(llvm_err)?;
        let lp = self.block(f, "loop");
        let init = self.block(f, "scan.init");
        let head = self.block(f, "scan.head");
        let body = self.block(f, "scan.body");
        let next = self.block(f, "scan.next");
        let found = self.block(f, "found");
        let strip = self.block(f, "strip");
        let stripped = self.block(f, "stripped");
        let line_done = self.block(f, "line.done");
        let rest = self.block(f, "rest");
        let need = self.block(f, "need");
        let filled = self.block(f, "filled");
        let eof = self.block(f, "eof");
        let eof_line = self.block(f, "eof.line");
        let eof_empty = self.block(f, "eof.empty");
        let error = self.block(f, "error");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let at_end = self.b.build_int_compare(IntPredicate::EQ, pos_v, len_v, "end").map_err(llvm_err)?;
        self.b.build_conditional_branch(at_end, need, init).map_err(llvm_err)?;

        self.b.position_at_end(init);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        self.b.build_store(start_slot, pos_v).map_err(llvm_err)?;
        self.b.build_store(scan_slot, pos_v).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;

        self.b.position_at_end(head);
        let p = self.b.build_load(usize_ty, scan_slot, "p").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let end = self.b.build_int_compare(IntPredicate::EQ, p, len_v, "end").map_err(llvm_err)?;
        self.b.build_conditional_branch(end, rest, body).map_err(llvm_err)?;

        self.b.position_at_end(body);
        let at = self.offset(buf, p)?;
        let byte = self.b.build_load(i8_ty, at, "byte").map_err(llvm_err)?.into_int_value();
        let newline =
            self.b.build_int_compare(IntPredicate::EQ, byte, i8_ty.const_int(10, false), "nl").map_err(llvm_err)?;
        self.b.build_conditional_branch(newline, found, next).map_err(llvm_err)?;

        self.b.position_at_end(next);
        let p2 = self.b.build_int_add(p, usize_ty.const_int(1, false), "next").map_err(llvm_err)?;
        self.b.build_store(scan_slot, p2).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;

        self.b.position_at_end(found);
        let start = self.b.build_load(usize_ty, start_slot, "start").map_err(llvm_err)?.into_int_value();
        let p = self.b.build_load(usize_ty, scan_slot, "p").map_err(llvm_err)?.into_int_value();
        let count = self.b.build_int_sub(p, start, "count").map_err(llvm_err)?;
        let src = self.offset(buf, start)?;
        self.call(push, &[out.into(), src.into(), count.into()])?;
        let after = self.b.build_int_add(p, usize_ty.const_int(1, false), "after").map_err(llvm_err)?;
        self.b.build_store(pos, after).map_err(llvm_err)?;
        // A `\r\n` terminator leaves a `\r` at the end of the line; drop it, as `lines()` does.
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "line.len").map_err(llvm_err)?;
        let n = self.b.build_load(usize_ty, len_field, "n").map_err(llvm_err)?.into_int_value();
        let has = self.b.build_int_compare(IntPredicate::UGT, n, usize_ty.const_zero(), "has").map_err(llvm_err)?;
        self.b.build_conditional_branch(has, strip, line_done).map_err(llvm_err)?;

        self.b.position_at_end(strip);
        let n = self.b.build_load(usize_ty, len_field, "n").map_err(llvm_err)?.into_int_value();
        let last = self.b.build_int_sub(n, usize_ty.const_int(1, false), "last").map_err(llvm_err)?;
        let data_field = self.b.build_struct_gep(self.string_ty, out, 0, "line.ptr").map_err(llvm_err)?;
        let data = self.b.build_load(ptr_ty, data_field, "data").map_err(llvm_err)?.into_pointer_value();
        let last_at = self.offset(data, last)?;
        let c = self.b.build_load(i8_ty, last_at, "last.byte").map_err(llvm_err)?.into_int_value();
        let cr = self.b.build_int_compare(IntPredicate::EQ, c, i8_ty.const_int(13, false), "cr").map_err(llvm_err)?;
        self.b.build_conditional_branch(cr, stripped, line_done).map_err(llvm_err)?;

        self.b.position_at_end(stripped);
        self.b.build_store(len_field, last).map_err(llvm_err)?;
        self.b.build_unconditional_branch(line_done).map_err(llvm_err)?;

        self.b.position_at_end(line_done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

        self.b.position_at_end(rest);
        let start = self.b.build_load(usize_ty, start_slot, "start").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let count = self.b.build_int_sub(len_v, start, "count").map_err(llvm_err)?;
        let src = self.offset(buf, start)?;
        self.call(push, &[out.into(), src.into(), count.into()])?;
        self.b.build_store(pos, len_v).map_err(llvm_err)?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(need);
        let r = self.call(fill, &[err.into()])?.expect("fill returns a status").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "failed").map_err(llvm_err)?;
        let ended = self.b.build_int_compare(IntPredicate::EQ, r, i32_ty.const_zero(), "ended").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, error, filled).map_err(llvm_err)?;

        self.b.position_at_end(filled);
        self.b.build_conditional_branch(ended, eof, lp).map_err(llvm_err)?;

        self.b.position_at_end(eof);
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "line.len").map_err(llvm_err)?;
        let n = self.b.build_load(usize_ty, len_field, "n").map_err(llvm_err)?.into_int_value();
        let has = self.b.build_int_compare(IntPredicate::UGT, n, usize_ty.const_zero(), "has").map_err(llvm_err)?;
        self.b.build_conditional_branch(has, eof_line, eof_empty).map_err(llvm_err)?;

        self.b.position_at_end(eof_line);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(eof_empty);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(error);
        self.b.build_return(Some(&i32_ty.const_int(0xFFFF_FFFF, false))).map_err(llvm_err)?;
        Ok(f)
    }

    /// `in_read_to_string(out: *String, err: *i32) -> i32`: appends the rest of standard input to `out`. 0 is
    /// success and -1 a read error, whose OS code is stored in `err`.
    fn in_read_to_string(
        &mut self,
        push: FunctionValue<'ctx>,
        fill: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (buf, pos, len) = self.in_globals();
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let f = self.function("carrot_rt_in_read_to_string", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let out = Self::ptr_param(f, 0);
        let err = Self::ptr_param(f, 1);
        let lp = self.block(f, "loop");
        let append = self.block(f, "append");
        let need = self.block(f, "need");
        let filled = self.block(f, "filled");
        let done = self.block(f, "done");
        let error = self.block(f, "error");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let at_end = self.b.build_int_compare(IntPredicate::EQ, pos_v, len_v, "end").map_err(llvm_err)?;
        self.b.build_conditional_branch(at_end, need, append).map_err(llvm_err)?;

        self.b.position_at_end(append);
        let pos_v = self.b.build_load(usize_ty, pos, "pos").map_err(llvm_err)?.into_int_value();
        let len_v = self.b.build_load(usize_ty, len, "len").map_err(llvm_err)?.into_int_value();
        let count = self.b.build_int_sub(len_v, pos_v, "count").map_err(llvm_err)?;
        let src = self.offset(buf, pos_v)?;
        self.call(push, &[out.into(), src.into(), count.into()])?;
        self.b.build_store(pos, len_v).map_err(llvm_err)?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(need);
        let r = self.call(fill, &[err.into()])?.expect("fill returns a status").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "failed").map_err(llvm_err)?;
        let ended = self.b.build_int_compare(IntPredicate::EQ, r, i32_ty.const_zero(), "ended").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, error, filled).map_err(llvm_err)?;
        self.b.position_at_end(filled);
        self.b.build_conditional_branch(ended, done, lp).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(error);
        self.b.build_return(Some(&i32_ty.const_int(0xFFFF_FFFF, false))).map_err(llvm_err)?;
        Ok(f)
    }

    /// `digits(v: i64, end) -> ptr`: writes the decimal digits of `v` (unsigned) backwards, ending just before `end`,
    /// and returns the first digit. Writes at most 20 bytes.
    fn digits(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i64_ty, ptr_ty) = (self.i64(), self.ptr_ty);
        let f = self.function("carrot_rt_digits", ptr_ty.fn_type(&[i64_ty.into(), ptr_ty.into()], false));
        let entry = self.b.get_insert_block().expect("positioned");
        let lp = self.block(f, "loop");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let v = self.b.build_phi(i64_ty, "v").map_err(llvm_err)?;
        let end = self.b.build_phi(ptr_ty, "end").map_err(llvm_err)?;
        let v_v = v.as_basic_value().into_int_value();
        let at = self.offset(end.as_basic_value().into_pointer_value(), self.usize_ty.const_all_ones())?;
        let ten = i64_ty.const_int(10, false);
        let digit = self.b.build_int_unsigned_rem(v_v, ten, "").map_err(llvm_err)?;
        let digit = self.b.build_int_truncate(digit, self.i8(), "").map_err(llvm_err)?;
        let ch = self.b.build_int_add(digit, self.i8().const_int(u64::from(b'0'), false), "").map_err(llvm_err)?;
        self.b.build_store(at, ch).map_err(llvm_err)?;
        let rest = self.b.build_int_unsigned_div(v_v, ten, "").map_err(llvm_err)?;
        let more = self.b.build_int_compare(IntPredicate::NE, rest, i64_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, lp, done).map_err(llvm_err)?;
        v.add_incoming(&[(&Self::int_param(f, 0), entry), (&rest, lp)]);
        end.add_incoming(&[(&Self::ptr_param(f, 1), entry), (&at, lp)]);

        self.b.position_at_end(done);
        self.b.build_return(Some(&at)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `write_u64(fd: i32, v: i64)`: writes `v` (unsigned) in decimal.
    fn write_u64(
        &mut self,
        write_all: FunctionValue<'ctx>,
        digits: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_write_u64", void.fn_type(&[self.i32().into(), self.i64().into()], false));
        let buf = self.buffer(24)?;
        let end = self.offset(buf, self.usize_ty.const_int(24, false))?;
        let start = self.call(digits, &[Self::int_param(f, 1).into(), end.into()])?.expect("digits returns a pointer");
        let start = start.into_pointer_value();
        let len = self.distance(start, end)?;
        self.call(write_all, &[Self::int_param(f, 0).into(), start.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `hex_digits(v: i64, end) -> ptr`: writes the hexadecimal digits of `v` backwards, ending just before `end`,
    /// and returns the first digit. Writes at most 16 bytes.
    fn hex_digits(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i64_ty, ptr_ty, i8_ty) = (self.i64(), self.ptr_ty, self.i8());
        let f = self.function("carrot_rt_hex_digits", ptr_ty.fn_type(&[i64_ty.into(), ptr_ty.into()], false));
        let entry = self.b.get_insert_block().expect("positioned");
        let lp = self.block(f, "loop");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let v = self.b.build_phi(i64_ty, "v").map_err(llvm_err)?;
        let end = self.b.build_phi(ptr_ty, "end").map_err(llvm_err)?;
        let v_v = v.as_basic_value().into_int_value();
        let at = self.offset(end.as_basic_value().into_pointer_value(), self.usize_ty.const_all_ones())?;
        let digit = self.b.build_and(v_v, i64_ty.const_int(15, false), "").map_err(llvm_err)?;
        let digit = self.b.build_int_truncate(digit, i8_ty, "").map_err(llvm_err)?;
        let ten = i8_ty.const_int(10, false);
        let below = self.b.build_int_compare(IntPredicate::ULT, digit, ten, "").map_err(llvm_err)?;
        let number = self.b.build_int_add(digit, i8_ty.const_int(u64::from(b'0'), false), "").map_err(llvm_err)?;
        let letter = self.b.build_int_add(digit, i8_ty.const_int(u64::from(b'a') - 10, false), "").map_err(llvm_err)?;
        let number_bv: BasicValueEnum<'ctx> = number.into();
        let letter_bv: BasicValueEnum<'ctx> = letter.into();
        let ch = self.b.build_select(below, number_bv, letter_bv, "ch").map_err(llvm_err)?.into_int_value();
        self.b.build_store(at, ch).map_err(llvm_err)?;
        let rest = self.b.build_right_shift(v_v, i64_ty.const_int(4, false), false, "").map_err(llvm_err)?;
        let more = self.b.build_int_compare(IntPredicate::NE, rest, i64_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, lp, done).map_err(llvm_err)?;
        v.add_incoming(&[(&Self::int_param(f, 0), entry), (&rest, lp)]);
        end.add_incoming(&[(&Self::ptr_param(f, 1), entry), (&at, lp)]);
        self.b.position_at_end(done);
        self.b.build_return(Some(&at)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `write_hex(fd: i32, v: i64)`: writes `v` (unsigned) in hexadecimal, on Windows only.
    fn write_hex(
        &mut self,
        write_all: FunctionValue<'ctx>,
        hex_digits: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_write_hex", void.fn_type(&[self.i32().into(), self.i64().into()], false));
        let buf = self.buffer(20)?;
        let end = self.offset(buf, self.usize_ty.const_int(20, false))?;
        let start =
            self.call(hex_digits, &[Self::int_param(f, 1).into(), end.into()])?.expect("hex_digits returns a pointer");
        let start = start.into_pointer_value();
        let len = self.distance(start, end)?;
        self.call(write_all, &[Self::int_param(f, 0).into(), start.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    // ----- panics ----------------------------------------------------------------------

    /// `die()`: flushes standard output, then aborts the process, without the Windows "abnormal program
    /// termination" message.
    fn die(&mut self, flush: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_die", void.fn_type(&[], false));
        self.mark_noreturn(f);
        self.call(flush, &[])?;
        let abort = platform::abort(self.cx, self.module, self.windows)?;
        self.call(abort, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    /// `carrot_panic_begin()`: the stable entry symbol every panic path calls before it prints or aborts
    /// (`spec/debug.md`, DBG1), so `break carrot_panic_begin` stops with the full stack. It is externally visible
    /// (the linker and `globaldce` keep it even in a program that cannot panic) and empty: it is a breakpoint, not
    /// code, and `noinline` keeps it from being folded into the caller.
    fn panic_begin(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let f = self.module.add_function(
            "carrot_panic_begin",
            self.cx.void_type().fn_type(&[], false),
            Some(Linkage::External),
        );
        let noinline = self.cx.create_enum_attribute(Attribute::get_named_enum_kind_id("noinline"), 0);
        f.add_attribute(AttributeLoc::Function, noinline);
        self.b.position_at_end(self.cx.append_basic_block(f, "entry"));
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `panic_start(file, file_len: usize, line: i32, col: i32)`: flushes standard output, then writes
    /// `path:LINE:COL: panic: ` to stderr.
    fn panic_start(
        &mut self,
        write_all: FunctionValue<'ctx>,
        write_u64: FunctionValue<'ctx>,
        flush: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let ty = void.fn_type(&[self.ptr_ty.into(), self.usize_ty.into(), i32_ty.into(), i32_ty.into()], false);
        // Synchronize publication of the cleanup snapshot with panics from other tasks.
        if self.module.get_function("carrot_before_panic").is_some() {
            let lock = self.module.add_global(self.i32(), None, "carrot_cleanup_lock");
            lock.set_linkage(Linkage::Internal);
            lock.set_initializer(&self.i32().const_zero());
            self.function("carrot_cleanup_acquire", void.fn_type(&[], false));
            self.lock_global("carrot_cleanup_lock")?;
            self.b.build_return(None).map_err(llvm_err)?;
            self.function("carrot_cleanup_release", void.fn_type(&[], false));
            self.unlock_global("carrot_cleanup_lock")?;
            self.b.build_return(None).map_err(llvm_err)?;
        }
        let f = self.function("carrot_rt_panic_start", ty);
        if let Some(cleanup) = self.module.get_function("carrot_before_panic") {
            self.call(cleanup, &[])?;
        }
        self.call(flush, &[])?;
        if let Some(context) = self.module.get_function("carrot_write_panic_context") {
            self.call(context, &[])?;
        }
        let stderr = i32_ty.const_int(2, false);
        self.call(write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(write_all, 2, b":")?;
        let line = self.b.build_int_z_extend(Self::int_param(f, 2), i64_ty, "").map_err(llvm_err)?;
        self.call(write_u64, &[stderr.into(), line.into()])?;
        self.write_const(write_all, 2, b":")?;
        let col = self.b.build_int_z_extend(Self::int_param(f, 3), i64_ty, "").map_err(llvm_err)?;
        self.call(write_u64, &[stderr.into(), col.into()])?;
        self.write_const(write_all, 2, b": panic: ")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// The parameter types shared by the panic functions after their first two.
    fn location_params(&self) -> [BasicMetadataTypeEnum<'ctx>; 4] {
        [self.ptr_ty.into(), self.usize_ty.into(), self.i32().into(), self.i32().into()]
    }

    /// Calls `panic_start` with parameters 2..6 of `f`.
    fn start_panic(&self, panic_start: FunctionValue<'ctx>, f: FunctionValue<'ctx>) -> GenResult<()> {
        let args: Vec<BasicMetadataValueEnum<'ctx>> =
            (2..6).map(|i| f.get_nth_param(i).expect("panic functions have 6 parameters").into()).collect();
        self.call(panic_start, &args)?;
        Ok(())
    }

    /// `panic(msg, msg_len: usize, file, file_len: usize, line: i32, col: i32)`
    fn panic(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let params = [&[self.ptr_ty.into(), self.usize_ty.into()][..], &self.location_params()[..]].concat();
        let f = self.function("carrot_rt_panic", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        self.start_panic(h.panic_start, f)?;
        let stderr = self.i32().const_int(2, false);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b"\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    /// `panic_ctx(msg, msg_len: usize, snip, snip_len: usize, file, file_len: usize, line: i32, col: i32)`
    fn panic_ctx(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let params = [
            &[self.ptr_ty.into(), self.usize_ty.into(), self.ptr_ty.into(), self.usize_ty.into()][..],
            &self.location_params()[..],
        ]
        .concat();
        let f = self.function("carrot_rt_panic_ctx", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        let loc_args: Vec<BasicMetadataValueEnum<'ctx>> =
            (4..8).map(|i| f.get_nth_param(i).expect("panic_ctx has 8 params").into()).collect();
        self.call(h.panic_start, &loc_args)?;
        let stderr = self.i32().const_int(2, false);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b"\n")?;
        let snip_len = Self::int_param(f, 3);
        let has_snip =
            self.b.build_int_compare(IntPredicate::NE, snip_len, self.usize_ty.const_zero(), "").map_err(llvm_err)?;
        let show = self.block(f, "show.snip");
        let after = self.block(f, "after.snip");
        self.b.build_conditional_branch(has_snip, show, after).map_err(llvm_err)?;
        self.b.position_at_end(show);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 2).into(), snip_len.into()])?;
        self.b.build_unconditional_branch(after).map_err(llvm_err)?;
        self.b.position_at_end(after);
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    /// `panic_with_str(prefix, prefix_len, extra, extra_len, file, file_len, line, col)`
    fn panic_with_str(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let params = [
            &[self.ptr_ty.into(), self.usize_ty.into(), self.ptr_ty.into(), self.usize_ty.into()][..],
            &self.location_params()[..],
        ]
        .concat();
        let f = self.function("carrot_rt_panic_with_str", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        let loc_args: Vec<BasicMetadataValueEnum<'ctx>> =
            (4..8).map(|i| f.get_nth_param(i).expect("8 params").into()).collect();
        self.call(h.panic_start, &loc_args)?;
        let stderr = self.i32().const_int(2, false);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b": ")?;
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 2).into(), Self::int_param(f, 3).into()])?;
        self.write_const(h.write_all, 2, b"\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    /// Writes `val: i64` to stderr (signed when `signed` is true).
    fn write_int64(
        &mut self,
        h: &Helpers<'ctx>,
        f: FunctionValue<'ctx>,
        val: IntValue<'ctx>,
        signed: IntValue<'ctx>,
        tag: &str,
    ) -> GenResult<()> {
        let stderr = self.i32().const_int(2, false);
        let zero = self.i64().const_zero();
        let is_neg = self.b.build_int_compare(IntPredicate::SLT, val, zero, "").map_err(llvm_err)?;
        let neg = self.b.build_and(signed, is_neg, "").map_err(llvm_err)?;
        let neg_bb = self.block(f, &format!("{tag}.neg"));
        let pos_bb = self.block(f, &format!("{tag}.pos"));
        let done_bb = self.block(f, &format!("{tag}.done"));
        self.b.build_conditional_branch(neg, neg_bb, pos_bb).map_err(llvm_err)?;
        self.b.position_at_end(neg_bb);
        self.write_const(h.write_all, 2, b"-")?;
        let mag = self.b.build_int_sub(zero, val, "").map_err(llvm_err)?;
        self.call(h.write_u64, &[stderr.into(), mag.into()])?;
        self.b.build_unconditional_branch(done_bb).map_err(llvm_err)?;
        self.b.position_at_end(pos_bb);
        self.call(h.write_u64, &[stderr.into(), val.into()])?;
        self.b.build_unconditional_branch(done_bb).map_err(llvm_err)?;
        self.b.position_at_end(done_bb);
        Ok(())
    }

    /// `panic_with_int(prefix, prefix_len, val: i64, signed: i1, file, file_len, line, col)`
    fn panic_with_int(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let params = [
            &[self.ptr_ty.into(), self.usize_ty.into(), self.i64().into(), self.cx.bool_type().into()][..],
            &self.location_params()[..],
        ]
        .concat();
        let f = self.function("carrot_rt_panic_with_int", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        let loc_args: Vec<BasicMetadataValueEnum<'ctx>> =
            (4..8).map(|i| f.get_nth_param(i).expect("8 params").into()).collect();
        self.call(h.panic_start, &loc_args)?;
        let stderr = self.i32().const_int(2, false);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b": ")?;
        self.write_int64(h, f, Self::int_param(f, 2), Self::int_param(f, 3), "int")?;
        self.write_const(h.write_all, 2, b"\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    /// `panic_overflow(verb, verb_len, lhs: i64, rhs: i64, signed: i1, binary: i1, file, file_len, line, col)`
    fn panic_overflow(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i1_ty = self.cx.bool_type();
        let params = [
            &[
                self.ptr_ty.into(),
                self.usize_ty.into(),
                self.i64().into(),
                self.i64().into(),
                i1_ty.into(),
                i1_ty.into(),
            ][..],
            &self.location_params()[..],
        ]
        .concat();
        let f = self.function("carrot_rt_panic_overflow", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        let loc_args: Vec<BasicMetadataValueEnum<'ctx>> =
            (6..10).map(|i| f.get_nth_param(i).expect("10 params").into()).collect();
        self.call(h.panic_start, &loc_args)?;
        self.write_const(h.write_all, 2, b"attempt to ")?;
        let stderr = self.i32().const_int(2, false);
        self.call(h.write_all, &[stderr.into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b" with overflow: ")?;
        let signed = Self::int_param(f, 4);
        self.write_int64(h, f, Self::int_param(f, 2), signed, "lhs")?;
        let bin = Self::int_param(f, 5);
        let rhs_bb = self.block(f, "ovf.rhs");
        let end_bb = self.block(f, "ovf.end");
        self.b.build_conditional_branch(bin, rhs_bb, end_bb).map_err(llvm_err)?;
        self.b.position_at_end(rhs_bb);
        self.write_const(h.write_all, 2, b", ")?;
        self.write_int64(h, f, Self::int_param(f, 3), signed, "rhs")?;
        self.b.build_unconditional_branch(end_bb).map_err(llvm_err)?;
        self.b.position_at_end(end_bb);
        self.write_const(h.write_all, 2, b"\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }
    fn panic_bounds(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let params = [&[self.i64().into(), self.i64().into()][..], &self.location_params()[..]].concat();
        let f = self.function("carrot_rt_panic_bounds", self.cx.void_type().fn_type(&params, false));
        self.mark_noreturn(f);
        self.call(h.panic_begin, &[])?;
        self.start_panic(h.panic_start, f)?;
        let stderr = self.i32().const_int(2, false);
        self.write_const(h.write_all, 2, b"index out of bounds: the index is ")?;
        self.call(h.write_u64, &[stderr.into(), Self::int_param(f, 0).into()])?;
        self.write_const(h.write_all, 2, b" but the length is ")?;
        self.call(h.write_u64, &[stderr.into(), Self::int_param(f, 1).into()])?;
        self.write_const(h.write_all, 2, b"\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    // ----- backtraces and the stack guard ----------------------------------------------

    /// The frame table entry the code generator emits with `-g` (`spec/debug.md`, DBG2): the function's address,
    /// its name and its source file as pointer-and-length pairs, the declaration line, and whether the backtrace
    /// stops after this frame (the process entry point, above which only the C runtime and libc are left, whose
    /// addresses the table would misattribute). `emit/frames.rs` builds the same struct; the two definitions must
    /// stay in sync.
    fn frame_entry_ty(&self) -> StructType<'ctx> {
        let (ptr_ty, usize_ty, i32_ty, i1_ty) = (self.ptr_ty, self.usize_ty, self.i32(), self.cx.bool_type());
        self.cx.struct_type(
            &[
                ptr_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
                ptr_ty.into(),
                usize_ty.into(),
                i32_ty.into(),
                i1_ty.into(),
            ],
            false,
        )
    }

    /// `print_backtrace()`: writes `stack backtrace:` and the frames above the panic runtime to stderr. The first
    /// two frames (this function and `carrot_rt_panic`) are hidden, on Windows by the capture's skip count. A frame the
    /// `-g` table names prints `  #N  at <file>:<line> in <name>`; every other frame prints its raw address.
    fn print_backtrace(&mut self, walk_stack: bool) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_print_backtrace", void.fn_type(&[], false));
        if !walk_stack {
            // Android still emits native debug information, even though its minimum API
            // cannot do a libc backtrace. Keep the frame-table declaration for codegen.
            if self.android {
                self.module.add_function(
                    "carrot_rt_frame_info",
                    self.ptr_ty.fn_type(&[self.i64().into()], false),
                    Some(Linkage::External),
                );
            }
            self.b.build_return(None).map_err(llvm_err)?;
        } else if self.windows {
            self.print_backtrace_windows(f)?;
        } else {
            self.print_backtrace_unix(f)?;
        }
        Ok(f)
    }

    /// One line of the backtrace: `  #index` and then either the symbolized entry or the raw address. The entry
    /// point's own frame (marked `stop`) is not printed: it is the C wrapper above the program's `main`, and the
    /// trace ends after the frame before it.
    fn print_frame_at(
        &mut self,
        f: FunctionValue<'ctx>,
        info: PointerValue<'ctx>,
        index: IntValue<'ctx>,
        addr: IntValue<'ctx>,
        continue_bb: BasicBlock<'ctx>,
        stop_bb: BasicBlock<'ctx>,
    ) -> GenResult<()> {
        let write_all = self.module.get_function("carrot_rt_write_all").expect("write_all exists");
        let write_u64 = self.module.get_function("carrot_rt_write_u64").expect("write_u64 exists");
        let write_hex = self.module.get_function("carrot_rt_write_hex").expect("write_hex exists");
        let (i64_ty, i32_ty) = (self.i64(), self.i32());
        let entry = self.frame_entry_ty();
        let stderr = i32_ty.const_int(2, false);
        // A frame the table does not know (every frame without `-g`) answers `null`: it prints its raw address and
        // has no `stop` flag to read. The entry point is not printed; it ends the trace.
        let info_i = self.b.build_ptr_to_int(info, i64_ty, "").map_err(llvm_err)?;
        let known =
            self.b.build_int_compare(IntPredicate::NE, info_i, i64_ty.const_zero(), "known").map_err(llvm_err)?;
        let check_stop = self.block(f, "frame.check.stop");
        let line_bb = self.block(f, "frame.line");
        self.b.build_conditional_branch(known, check_stop, line_bb).map_err(llvm_err)?;
        self.b.position_at_end(check_stop);
        let stop_ptr = self.b.build_struct_gep(entry, info, 6, "stop").map_err(llvm_err)?;
        let stop = self.b.build_load(self.cx.bool_type(), stop_ptr, "").map_err(llvm_err)?.into_int_value();
        let is_stop = self
            .b
            .build_int_compare(IntPredicate::NE, stop, self.cx.bool_type().const_zero(), "is.stop")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(is_stop, stop_bb, line_bb).map_err(llvm_err)?;
        self.b.position_at_end(line_bb);
        self.write_const(write_all, 2, b"  #")?;
        let index64 = self.b.build_int_z_extend(index, i64_ty, "").map_err(llvm_err)?;
        self.call(write_u64, &[stderr.into(), index64.into()])?;
        let sym = self.block(f, "frame.sym");
        let raw = self.block(f, "frame.raw");
        let done = self.block(f, "frame.done");
        self.b.build_conditional_branch(known, sym, raw).map_err(llvm_err)?;
        self.b.position_at_end(sym);
        let name_ptr = self.b.build_struct_gep(entry, info, 1, "name").map_err(llvm_err)?;
        let name = self.b.build_load(self.ptr_ty, name_ptr, "").map_err(llvm_err)?.into_pointer_value();
        let name_len = self.b.build_struct_gep(entry, info, 2, "name.len").map_err(llvm_err)?;
        let name_len = self.b.build_load(self.usize_ty, name_len, "").map_err(llvm_err)?.into_int_value();
        let file_ptr = self.b.build_struct_gep(entry, info, 3, "file").map_err(llvm_err)?;
        let file = self.b.build_load(self.ptr_ty, file_ptr, "").map_err(llvm_err)?.into_pointer_value();
        let file_len = self.b.build_struct_gep(entry, info, 4, "file.len").map_err(llvm_err)?;
        let file_len = self.b.build_load(self.usize_ty, file_len, "").map_err(llvm_err)?.into_int_value();
        let line_ptr = self.b.build_struct_gep(entry, info, 5, "line").map_err(llvm_err)?;
        let line = self.b.build_load(i32_ty, line_ptr, "").map_err(llvm_err)?.into_int_value();
        self.write_const(write_all, 2, b"  at ")?;
        self.call(write_all, &[stderr.into(), file.into(), file_len.into()])?;
        self.write_const(write_all, 2, b":")?;
        let line64 = self.b.build_int_z_extend(line, i64_ty, "").map_err(llvm_err)?;
        self.call(write_u64, &[stderr.into(), line64.into()])?;
        self.write_const(write_all, 2, b" in ")?;
        self.call(write_all, &[stderr.into(), name.into(), name_len.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(raw);
        self.write_const(write_all, 2, b"  0x")?;
        self.call(write_hex, &[stderr.into(), addr.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.write_const(write_all, 2, b"\n")?;
        self.b.build_unconditional_branch(continue_bb).map_err(llvm_err)?;
        Ok(())
    }

    fn print_backtrace_unix(&mut self, f: FunctionValue<'ctx>) -> GenResult<()> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let backtrace = libc(self.module, "backtrace", i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], false));
        let symbols = libc(
            self.module,
            "backtrace_symbols_fd",
            self.cx.void_type().fn_type(&[ptr_ty.into(), i32_ty.into(), i32_ty.into()], false),
        );
        // The frame table lookup the code generator defines (`spec/debug.md`, DBG2): `null` when the binary was
        // built without `-g`, which is what keeps the trace below byte-identical to the pre-table format.
        let frame_info = self.module.add_function(
            "carrot_rt_frame_info",
            self.ptr_ty.fn_type(&[self.i64().into()], false),
            Some(Linkage::External),
        );
        let write_all = self.module.get_function("carrot_rt_write_all").expect("write_all exists");
        let buf = self.b.build_alloca(ptr_ty.array_type(BACKTRACE_FRAMES), "frames").map_err(llvm_err)?;
        let n = self
            .call(backtrace, &[buf.into(), i32_ty.const_int(u64::from(BACKTRACE_FRAMES), false).into()])?
            .expect("backtrace returns a count")
            .into_int_value();
        let hidden = i32_ty.const_int(2, false);
        let enough = self.b.build_int_compare(IntPredicate::SGT, n, hidden, "enough").map_err(llvm_err)?;
        let show = self.block(f, "show");
        let table = self.block(f, "table");
        let legacy = self.block(f, "legacy");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(enough, show, done).map_err(llvm_err)?;
        self.b.position_at_end(show);
        self.write_const(write_all, 2, b"stack backtrace:\n")?;
        // Probe the first visible frame: when the table names it, every frame goes through the same printer.
        let first = unsafe { self.b.build_in_bounds_gep(ptr_ty, buf, &[hidden], "first") }.map_err(llvm_err)?;
        let first = self.b.build_load(ptr_ty, first, "").map_err(llvm_err)?.into_pointer_value();
        let first = self.b.build_ptr_to_int(first, self.i64(), "first").map_err(llvm_err)?;
        let info = self.call(frame_info, &[first.into()])?.expect("the lookup returns an entry pointer");
        let info_i = self.b.build_ptr_to_int(info.into_pointer_value(), self.i64(), "").map_err(llvm_err)?;
        let has =
            self.b.build_int_compare(IntPredicate::NE, info_i, self.i64().const_zero(), "known").map_err(llvm_err)?;
        self.b.build_conditional_branch(has, table, legacy).map_err(llvm_err)?;
        self.b.position_at_end(table);
        let index = self.b.build_alloca(i32_ty, "i").map_err(llvm_err)?;
        self.b.build_store(index, hidden).map_err(llvm_err)?;
        let header = self.block(f, "frame.header");
        let body = self.block(f, "frame.body");
        let latch = self.block(f, "frame.next");
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(header);
        let i = self.b.build_load(i32_ty, index, "i").map_err(llvm_err)?.into_int_value();
        let more = self.b.build_int_compare(IntPredicate::SLT, i, n, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, body, done).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let frame = unsafe { self.b.build_in_bounds_gep(ptr_ty, buf, &[i], "frame") }.map_err(llvm_err)?;
        let frame = self.b.build_load(ptr_ty, frame, "").map_err(llvm_err)?.into_pointer_value();
        let addr = self.b.build_ptr_to_int(frame, self.i64(), "addr").map_err(llvm_err)?;
        let info = self.call(frame_info, &[addr.into()])?.expect("the lookup returns an entry pointer");
        let shown = self.b.build_int_sub(i, hidden, "").map_err(llvm_err)?;
        self.print_frame_at(f, info.into_pointer_value(), shown, addr, latch, done)?;
        self.b.position_at_end(latch);
        let next = self.b.build_int_add(i, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(legacy);
        // No frame table (no `-g`): exactly the stage 0 trace.
        let start = unsafe { self.b.build_in_bounds_gep(ptr_ty, buf, &[hidden], "start") }.map_err(llvm_err)?;
        let count = self.b.build_int_sub(n, hidden, "count").map_err(llvm_err)?;
        self.call(symbols, &[start.into(), count.into(), i32_ty.const_int(2, false).into()])?;
        self.write_const(write_all, 2, b"  note: rebuild with `-g` for a symbolized backtrace\n")?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(())
    }

    fn print_backtrace_windows(&mut self, f: FunctionValue<'ctx>) -> GenResult<()> {
        let (i32_ty, ptr_ty, i64_ty) = (self.i32(), self.ptr_ty, self.i64());
        let capture = libc(
            self.module,
            "RtlCaptureStackBackTrace",
            self.cx.i16_type().fn_type(&[i32_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
        );
        let frame_info = self.module.add_function(
            "carrot_rt_frame_info",
            self.ptr_ty.fn_type(&[self.i64().into()], false),
            Some(Linkage::External),
        );
        let write_all = self.module.get_function("carrot_rt_write_all").expect("write_all exists");
        let buf = self.b.build_alloca(ptr_ty.array_type(BACKTRACE_FRAMES), "frames").map_err(llvm_err)?;
        // Skip this function and `carrot_rt_panic`, like the two frames hidden on Unix: the capture does not count
        // `RtlCaptureStackBackTrace` itself, so skipping three would drop the panicking function.
        let hidden = i32_ty.const_int(2, false);
        let n = self
            .call(
                capture,
                &[
                    hidden.into(),
                    i32_ty.const_int(u64::from(BACKTRACE_FRAMES), false).into(),
                    buf.into(),
                    ptr_ty.const_null().into(),
                ],
            )?
            .expect("RtlCaptureStackBackTrace returns a count")
            .into_int_value();
        let n = self.b.build_int_z_extend(n, i32_ty, "n").map_err(llvm_err)?;
        let enough = self.b.build_int_compare(IntPredicate::SGT, n, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let show = self.block(f, "show");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(enough, show, done).map_err(llvm_err)?;
        self.b.position_at_end(show);
        self.write_const(write_all, 2, b"stack backtrace:\n")?;
        let frame0 = self.b.build_load(ptr_ty, buf, "").map_err(llvm_err)?.into_pointer_value();
        let addr0 = self.b.build_ptr_to_int(frame0, i64_ty, "").map_err(llvm_err)?;
        let info0 = self.call(frame_info, &[addr0.into()])?.expect("the lookup returns an entry pointer");
        let info0_i = self.b.build_ptr_to_int(info0.into_pointer_value(), i64_ty, "").map_err(llvm_err)?;
        let raw_trace =
            self.b.build_int_compare(IntPredicate::EQ, info0_i, i64_ty.const_zero(), "").map_err(llvm_err)?;
        // Without `-g` the lookup answers `null` and every frame falls to its raw address, which is the stage 0
        // Windows trace; there is nothing else to preserve.
        let zero = i32_ty.const_zero();
        let index = self.b.build_alloca(i32_ty, "index").map_err(llvm_err)?;
        self.b.build_store(index, zero).map_err(llvm_err)?;
        let header = self.block(f, "frame.header");
        let body = self.block(f, "frame.body");
        let latch = self.block(f, "frame.next");
        let hint_bb = self.block(f, "frame.hint");
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(header);
        let i = self.b.build_load(i32_ty, index, "i").map_err(llvm_err)?.into_int_value();
        let more = self.b.build_int_compare(IntPredicate::SLT, i, n, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, body, hint_bb).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let frame = unsafe { self.b.build_in_bounds_gep(ptr_ty, buf, &[i], "frame") }.map_err(llvm_err)?;
        let frame = self.b.build_load(ptr_ty, frame, "").map_err(llvm_err)?.into_pointer_value();
        let addr = self.b.build_ptr_to_int(frame, i64_ty, "addr").map_err(llvm_err)?;
        let info = self.call(frame_info, &[addr.into()])?.expect("the lookup returns an entry pointer");
        self.print_frame_at(f, info.into_pointer_value(), i, addr, latch, done)?;
        self.b.position_at_end(latch);
        let next = self.b.build_int_add(i, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(hint_bb);
        let hint_msg = self.block(f, "frame.hint.msg");
        self.b.build_conditional_branch(raw_trace, hint_msg, done).map_err(llvm_err)?;
        self.b.position_at_end(hint_msg);
        self.write_const(write_all, 2, b"  note: rebuild with `-g` for a symbolized backtrace\n")?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(())
    }

    /// `install_stack_guard()`: makes the main thread's stack overflow a clear panic instead of a raw fault.
    fn install_stack_guard(
        &mut self,
        flush: FunctionValue<'ctx>,
        panic_begin: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let write_all = self.module.get_function("carrot_rt_write_all").expect("write_all exists");
        let in_handler = self.module.add_global(self.i32(), None, "carrot_rt_in_handler");
        in_handler.set_initializer(&self.i32().const_zero());
        in_handler.set_linkage(Linkage::Internal);
        let handler_ty = if self.windows {
            self.i32().fn_type(&[self.ptr_ty.into()], false)
        } else {
            // A `SA_SIGINFO` handler: the fault address in `siginfo_t` tells a stack overflow from another fault.
            void.fn_type(&[self.i32().into(), self.ptr_ty.into(), self.ptr_ty.into()], false)
        };
        let handler = self.module.add_function("carrot_rt_stack_overflow", handler_ty, Some(Linkage::Internal));
        let f = self.function("carrot_rt_install_stack_guard", void.fn_type(&[], false));
        if self.windows {
            self.install_stack_guard_windows(handler)?;
        } else {
            self.install_stack_guard_unix(handler)?;
        }
        // The handler itself: print a stable message and leave without running any drops, like a panic. The
        // Windows filter sees every exception, so it first makes sure this is a stack overflow.
        self.b.position_at_end(self.cx.append_basic_block(handler, "entry"));
        let overflow = if self.windows {
            let record = self
                .b
                .build_load(self.ptr_ty, Self::ptr_param(handler, 0), "record")
                .map_err(llvm_err)?
                .into_pointer_value();
            let code = self.b.build_load(self.i32(), record, "code").map_err(llvm_err)?.into_int_value();
            Some(
                self.b
                    .build_int_compare(
                        IntPredicate::EQ,
                        code,
                        self.i32().const_int(0xC000_00FD, false),
                        "stack_overflow",
                    )
                    .map_err(llvm_err)?,
            )
        } else {
            // A fault inside the guard region below the main thread's stack is a stack overflow; anything else
            // (a null `CPtr`, a bug) gets its own message.
            let info = Self::ptr_param(handler, 1);
            let offset = if self.darwin { 24 } else { 16 };
            let addr_ptr = self.offset(info, self.usize_ty.const_int(offset, false))?;
            let addr = self.b.build_load(self.ptr_ty, addr_ptr, "fault").map_err(llvm_err)?.into_pointer_value();
            let addr = self.b.build_ptr_to_int(addr, self.usize_ty, "addr").map_err(llvm_err)?;
            let lo = self
                .module
                .get_global("carrot_rt_stack_lo")
                .map(|g| g.as_pointer_value())
                .expect("the guard installs the stack bounds");
            let lo = self.b.build_load(self.usize_ty, lo, "stack_lo").map_err(llvm_err)?.into_int_value();
            let margin = self.usize_ty.const_int(1 << 20, false);
            let low = self.b.build_int_sub(lo, margin, "low").map_err(llvm_err)?;
            let above = self.b.build_int_compare(IntPredicate::UGE, addr, low, "").map_err(llvm_err)?;
            let below = self.b.build_int_compare(IntPredicate::ULT, addr, lo, "").map_err(llvm_err)?;
            let main_overflow = self.b.build_and(above, below, "main_overflow").map_err(llvm_err)?;
            // A task runs on its own stack, with an inaccessible guard region below it. The context switch
            // records where the running stack starts (`taskrt.rs`), so a fault in that region is an overflow too.
            let cur = self
                .module
                .get_global("carrot_rt_cur_lo")
                .map(|g| g.as_pointer_value())
                .expect("the guard defines the running stack's bounds");
            let cur = self.b.build_load(self.usize_ty, cur, "cur_lo").map_err(llvm_err)?.into_int_value();
            let in_task = self
                .b
                .build_int_compare(IntPredicate::NE, cur, self.usize_ty.const_zero(), "in_task")
                .map_err(llvm_err)?;
            let guard = self.usize_ty.const_int(crate::taskrt::GUARD, false);
            let guard_low = self.b.build_int_sub(cur, guard, "guard_low").map_err(llvm_err)?;
            let above = self.b.build_int_compare(IntPredicate::UGE, addr, guard_low, "").map_err(llvm_err)?;
            let below = self.b.build_int_compare(IntPredicate::ULT, addr, cur, "").map_err(llvm_err)?;
            let in_guard = self.b.build_and(above, below, "").map_err(llvm_err)?;
            let task_overflow = self.b.build_and(in_task, in_guard, "task_overflow").map_err(llvm_err)?;
            Some(self.b.build_or(main_overflow, task_overflow, "stack_overflow").map_err(llvm_err)?)
        };
        let guard = in_handler.as_pointer_value();
        let check = self.block(handler, "check");
        let first = self.block(handler, "first");
        let nested = self.block(handler, "nested");
        let exit = self.exit_function();
        match overflow {
            Some(overflow) if self.windows => {
                // A vectored filter sees every exception: anything that is not a stack overflow goes on to the
                // operating system's own handling.
                let pass = self.block(handler, "pass");
                self.b.build_conditional_branch(overflow, check, pass).map_err(llvm_err)?;
                self.b.position_at_end(pass);
                self.b.build_return(Some(&self.i32().const_zero())).map_err(llvm_err)?;
            }
            Some(overflow) => {
                let other = self.block(handler, "other");
                self.b.build_conditional_branch(overflow, check, other).map_err(llvm_err)?;
                self.b.position_at_end(other);
                self.call(panic_begin, &[])?;
                self.call(flush, &[])?;
                self.write_const(write_all, 2, b"panic: invalid memory access\n")?;
                self.call(exit, &[self.i32().const_int(134, false).into()])?;
                self.b.build_unreachable().map_err(llvm_err)?;
            }
            None => {
                self.b.build_unconditional_branch(check).map_err(llvm_err)?;
            }
        }
        self.b.position_at_end(check);
        let seen = self.b.build_load(self.i32(), guard, "seen").map_err(llvm_err)?.into_int_value();
        let again = self
            .b
            .build_int_compare(IntPredicate::NE, seen, self.i32().const_zero(), "in_handler")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(again, nested, first).map_err(llvm_err)?;
        self.b.position_at_end(first);
        self.b.build_store(guard, self.i32().const_int(1, false)).map_err(llvm_err)?;
        self.call(panic_begin, &[])?;
        self.call(flush, &[])?;
        self.write_const(write_all, 2, b"panic: stack overflow\n")?;
        self.call(exit, &[self.i32().const_int(134, false).into()])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        // Reentered because the handler itself faulted: leave without trying to print again.
        self.b.position_at_end(nested);
        self.call(exit, &[self.i32().const_int(134, false).into()])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }

    fn install_stack_guard_unix(&mut self, handler: FunctionValue<'ctx>) -> GenResult<()> {
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let memset =
            libc(self.module, "memset", ptr_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), usize_ty.into()], false));
        let lo_global = self.module.add_global(usize_ty, None, "carrot_rt_stack_lo");
        lo_global.set_initializer(&usize_ty.const_zero());
        lo_global.set_linkage(Linkage::Internal);
        // The low end of the usable stack a thread is running a task on, or 0 (`taskrt.rs`). It is external so the
        // task runtime, linked in later, shares it.
        let cur_lo = self.module.add_global(usize_ty, None, "carrot_rt_cur_lo");
        cur_lo.set_initializer(&usize_ty.const_zero());
        cur_lo.set_thread_local(true);
        // The bounds of the main thread's stack tell the handler whether a fault is a stack overflow.
        let pthread_self = libc(self.module, "pthread_self", ptr_ty.fn_type(&[], false));
        let thread = self.call(pthread_self, &[])?.expect("pthread_self returns a thread").into_pointer_value();
        if self.darwin {
            let top_of = libc(self.module, "pthread_get_stackaddr_np", ptr_ty.fn_type(&[ptr_ty.into()], false));
            let size_of = libc(self.module, "pthread_get_stacksize_np", usize_ty.fn_type(&[ptr_ty.into()], false));
            let top = self.call(top_of, &[thread.into()])?.expect("a stack address").into_pointer_value();
            let size = self.call(size_of, &[thread.into()])?.expect("a stack size").into_int_value();
            let top = self.b.build_ptr_to_int(top, usize_ty, "stack_top").map_err(llvm_err)?;
            let lo = self.b.build_int_sub(top, size, "stack_lo").map_err(llvm_err)?;
            self.b.build_store(lo_global.as_pointer_value(), lo).map_err(llvm_err)?;
        } else {
            let getattr =
                libc(self.module, "pthread_getattr_np", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            let attr = self.b.build_alloca(usize_ty.array_type(16), "attr").map_err(llvm_err)?;
            self.call(memset, &[attr.into(), i32_ty.const_zero().into(), usize_ty.const_int(128, false).into()])?;
            self.call(getattr, &[thread.into(), attr.into()])?;
            let lo_slot = self.b.build_alloca(usize_ty, "lo_slot").map_err(llvm_err)?;
            let size_slot = self.b.build_alloca(usize_ty, "size_slot").map_err(llvm_err)?;
            let getstack = libc(
                self.module,
                "pthread_attr_getstack",
                i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
            );
            self.call(getstack, &[attr.into(), lo_slot.into(), size_slot.into()])?;
            let destroy = libc(self.module, "pthread_attr_destroy", i32_ty.fn_type(&[ptr_ty.into()], false));
            self.call(destroy, &[attr.into()])?;
            let lo = self.b.build_load(usize_ty, lo_slot, "stack_lo").map_err(llvm_err)?.into_int_value();
            let size = self.b.build_load(usize_ty, size_slot, "stack_size").map_err(llvm_err)?.into_int_value();
            self.b.build_store(lo_global.as_pointer_value(), lo).map_err(llvm_err)?;
            let _ = size;
        }
        let sigaltstack = libc(self.module, "sigaltstack", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let sigaction =
            libc(self.module, "sigaction", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false));
        let alt = self.module.add_global(self.cx.i8_type().array_type(ALT_STACK), None, "carrot_rt_altstack");
        alt.set_initializer(&self.cx.i8_type().array_type(ALT_STACK).const_zero());
        alt.set_linkage(Linkage::Internal);
        let (sp_offset, flags_offset, size_offset) = if self.darwin { (0u64, 16u64, 8u64) } else { (0, 8, 16) };
        // stack_t: three pointer-sized fields, in the platform's order.
        let st = self.b.build_alloca(self.usize_ty.array_type(3), "stack_t").map_err(llvm_err)?;
        self.call(memset, &[st.into(), i32_ty.const_zero().into(), usize_ty.const_int(24, false).into()])?;
        let sp = self.offset(st, usize_ty.const_int(sp_offset, false))?;
        self.b.build_store(sp, alt.as_pointer_value()).map_err(llvm_err)?;
        let size = self.offset(st, usize_ty.const_int(size_offset, false))?;
        self.b.build_store(size, usize_ty.const_int(u64::from(ALT_STACK), false)).map_err(llvm_err)?;
        let flags = self.offset(st, usize_ty.const_int(flags_offset, false))?;
        self.b.build_store(flags, i32_ty.const_zero()).map_err(llvm_err)?;
        self.call(sigaltstack, &[st.into(), ptr_ty.const_null().into()])?;

        let (sa_handler_offset, sa_flags_offset, onstack, reset, siginfo) = if self.darwin {
            (0, 12, 0x0001, 0x0004, 0x0040)
        } else if self.android {
            (8, 0, 0x0800_0000, 0x8000_0000, 0x4)
        } else {
            (0, 136, 0x0800_0000, 0x8000_0000, 0x4)
        };
        // struct sigaction: zeroed, with the handler and SA_ONSTACK | SA_RESETHAND set at the platform's offsets.
        let act = self.b.build_alloca(self.usize_ty.array_type(19), "sigaction").map_err(llvm_err)?;
        self.call(memset, &[act.into(), i32_ty.const_zero().into(), usize_ty.const_int(152, false).into()])?;
        let sa_handler = self.offset(act, usize_ty.const_int(sa_handler_offset, false))?;
        self.b.build_store(sa_handler, handler.as_global_value().as_pointer_value()).map_err(llvm_err)?;
        let sa_flags = self.offset(act, usize_ty.const_int(sa_flags_offset, false))?;
        self.b.build_store(sa_flags, i32_ty.const_int(onstack | reset | siginfo, false)).map_err(llvm_err)?;
        const SIGSEGV: u64 = 11;
        self.call(sigaction, &[i32_ty.const_int(SIGSEGV, false).into(), act.into(), ptr_ty.const_null().into()])?;
        if self.darwin {
            // macOS reports an access to a mapped but inaccessible page, such as the guard below a task stack, as
            // `SIGBUS` rather than `SIGSEGV`.
            const SIGBUS_DARWIN: u64 = 10;
            self.call(
                sigaction,
                &[i32_ty.const_int(SIGBUS_DARWIN, false).into(), act.into(), ptr_ty.const_null().into()],
            )?;
        }
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(())
    }

    fn install_stack_guard_windows(&mut self, handler: FunctionValue<'ctx>) -> GenResult<()> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        // The system's default guarantee is only a few kilobytes once the exception dispatcher has run, which leaves
        // the filter too little stack to flush and write reliably. Ask for the same room the Unix handler gets, so
        // the message is written every time instead of the process dying silently on some runs.
        let guarantee = libc(self.module, "SetThreadStackGuarantee", i32_ty.fn_type(&[ptr_ty.into()], false));
        let request = self.b.build_alloca(i32_ty, "stack_guarantee").map_err(llvm_err)?;
        self.b.build_store(request, i32_ty.const_int(u64::from(STACK_GUARANTEE), false)).map_err(llvm_err)?;
        self.call(guarantee, &[request.into()])?;
        let add =
            libc(self.module, "AddVectoredExceptionHandler", ptr_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false));
        self.call(add, &[i32_ty.const_int(1, false).into(), handler.as_global_value().as_pointer_value().into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(())
    }

    /// `_exit(code)`, shared by the signal and exception handlers: it does not run `atexit` hooks, so the handler's
    /// own flush is the only one.
    fn exit_function(&mut self) -> FunctionValue<'ctx> {
        let exit = libc(self.module, "_exit", self.cx.void_type().fn_type(&[self.i32().into()], false));
        self.mark_noreturn(exit);
        exit
    }

    // ----- strings ---------------------------------------------------------------------

    /// `alloc_string(out: *String, bytes, len: usize)`: a new `String` holding a copy of the bytes. An empty string
    /// does not allocate (null pointer, capacity 0).
    /// Decode from the original owner. In particular argv/env input may contain inline strings.
    fn text_parts(&mut self, place: PointerValue<'ctx>) -> GenResult<(PointerValue<'ctx>, IntValue<'ctx>)> {
        let data = self
            .call(self.module.get_function("carrot.sso.data").expect("text ABI"), &[place.into()])?
            .expect("data")
            .into_pointer_value();
        let len = self
            .call(self.module.get_function("carrot.sso.len").expect("text ABI"), &[place.into()])?
            .expect("len")
            .into_int_value();
        Ok((data, len))
    }

    /// The Carrot-owned String version of append. Raw runtime accumulators use the existing
    /// heap-only append routine until they hand their result to the program.
    fn string_value_push(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let f = self.function(
            "carrot_rt_string_value_push",
            self.cx.void_type().fn_type(&[self.ptr_ty.into(), self.ptr_ty.into(), self.usize_ty.into()], false),
        );
        let (s, src, count) = (Self::ptr_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let (_, len) = self.text_parts(s)?;
        let need = self.b.build_int_add(len, count, "required").map_err(llvm_err)?;
        let fits = self.b.build_int_compare(IntPredicate::UGE, need, len, "").map_err(llvm_err)?;
        let reserve = self.block(f, "reserve");
        let append = self.block(f, "append");
        let overflow = self.block(f, "overflow");
        self.b.build_conditional_branch(fits, reserve, overflow).map_err(llvm_err)?;
        self.b.position_at_end(reserve);
        let alloc = self.fn_alloc.expect("heap").as_global_value().as_pointer_value();
        let realloc = self.fn_realloc.expect("heap").as_global_value().as_pointer_value();
        let status = self
            .call(
                self.module.get_function("carrot.sso.reserve").expect("text ABI"),
                &[
                    s.into(),
                    need.into(),
                    alloc.into(),
                    realloc.into(),
                    self.ptr_ty.const_null().into(),
                    self.usize_ty.const_zero().into(),
                ],
            )?
            .expect("status")
            .into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, self.i32().const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, append, overflow).map_err(llvm_err)?;
        self.b.position_at_end(overflow);
        self.write_const(h.write_all, 2, b"panic: String capacity overflow\n")?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        self.b.position_at_end(append);
        let (ptr, _) = self.text_parts(s)?;
        let cap = self
            .call(self.module.get_function("carrot.sso.cap").expect("text ABI"), &[s.into()])?
            .expect("cap")
            .into_int_value();
        // SAFETY (LLVM): successful reserve makes the destination valid for count bytes.
        let tail = unsafe { self.b.build_gep(self.i8(), ptr, &[len], "tail") }.map_err(llvm_err)?;
        self.b.build_memmove(tail, 1, src, 1, count).map_err(llvm_err)?;
        self.call(
            self.module.get_function("carrot.sso.setlen").expect("text ABI"),
            &[s.into(), need.into(), cap.into()],
        )?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    fn alloc_string(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let void = self.cx.void_type();
        let f = self
            .function("carrot_rt_alloc_string", void.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let (out, bytes, len) = (Self::ptr_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let tiny = self
            .call(
                self.module.get_function("carrot.sso.init").expect("text ABI"),
                &[out.into(), bytes.into(), len.into(), len.into()],
            )?
            .expect("small flag")
            .into_int_value();
        let ready = self.block(f, "inline");
        let heap = self.block(f, "heap");
        self.b.build_conditional_branch(tiny, ready, heap).map_err(llvm_err)?;
        self.b.position_at_end(ready);
        self.b.build_return(None).map_err(llvm_err)?;
        self.b.position_at_end(heap);
        let field = |i: u32| self.b.build_struct_gep(self.string_ty, out, i, "").map_err(llvm_err);
        let (ptr_field, len_field, cap_field) = (field(0)?, field(1)?, field(2)?);
        self.b.build_store(ptr_field, ptr_ty.const_null()).map_err(llvm_err)?;
        self.b.build_store(len_field, len).map_err(llvm_err)?;
        self.b.build_store(cap_field, len).map_err(llvm_err)?;
        let alloc = self.block(f, "alloc");
        let copy = self.block(f, "copy");
        let done = self.block(f, "done");
        let empty = self.b.build_int_compare(IntPredicate::EQ, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, alloc).map_err(llvm_err)?;

        self.b.position_at_end(alloc);
        let positive =
            self.b.build_int_compare(IntPredicate::SGE, len, usize_ty.const_zero(), "addressable").map_err(llvm_err)?;
        let valid = self.block(f, "addressable");
        let invalid = self.block(f, "too.large");
        self.b.build_conditional_branch(positive, valid, invalid).map_err(llvm_err)?;
        self.b.position_at_end(invalid);
        self.write_const(h.write_all, 2, b"panic: String capacity overflow\n")?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        self.b.position_at_end(valid);
        let p = self.call_rt_alloc(len)?;
        self.b.build_unconditional_branch(copy).map_err(llvm_err)?;

        self.b.position_at_end(copy);
        self.b.build_memcpy(p, 1, bytes, 1, len).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.b.build_store(ptr_field, p).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `string_free(ptr, cap: usize)`: frees the buffer of a `String` unless it never allocated.
    fn string_free(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_string_free", void.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let release = self.block(f, "free");
        let done = self.block(f, "done");
        let empty = self
            .b
            .build_int_compare(IntPredicate::SLE, Self::int_param(f, 1), usize_ty.const_zero(), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, release).map_err(llvm_err)?;
        self.b.position_at_end(release);
        if let Some(release) = self.module.get_function("carrot_rt_small_release") {
            self.call(release, &[Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()])?;
        } else {
            self.call_rt_free(Self::ptr_param(f, 0))?;
        }
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `string_new(out: *String)`: an empty `String` (null buffer, no capacity).
    fn string_new(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_string_new", void.fn_type(&[self.ptr_ty.into()], false));
        self.b.build_store(Self::ptr_param(f, 0), self.string_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `string_clone(dst: *String, src: *String)`: a new buffer holding a copy of `src`.
    fn string_clone(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let ptr_ty = self.ptr_ty;
        let void = self.cx.void_type();
        let ty = void.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
        let f = self.function("carrot_rt_string_clone", ty);
        let src = Self::ptr_param(f, 1);
        let (bytes, len) = self.text_parts(src)?;
        self.call(h.alloc_string, &[Self::ptr_param(f, 0).into(), bytes.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `string_push_str(s: *String, ptr, len: usize)`: appends `len` bytes, growing the buffer to at least
    /// `len + len / 2 + 8` when it does not fit. An empty append does nothing.
    fn string_push_str(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let void = self.cx.void_type();
        let ty = void.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false);
        let f = self.function("carrot_rt_string_push_str", ty);
        let (s, bytes, len) = (Self::ptr_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let ptr_field = self.b.build_struct_gep(self.string_ty, s, 0, "").map_err(llvm_err)?;
        let len_field = self.b.build_struct_gep(self.string_ty, s, 1, "").map_err(llvm_err)?;
        let cap_field = self.b.build_struct_gep(self.string_ty, s, 2, "").map_err(llvm_err)?;

        let done = self.block(f, "done");
        let grow = self.block(f, "grow");
        let oom = self.block(f, "oom");
        let check_cap = self.block(f, "check.cap");
        let copy = self.block(f, "copy");
        let resize = self.block(f, "resize");
        let resized = self.block(f, "resized");

        let empty = self.b.build_int_compare(IntPredicate::EQ, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, grow).map_err(llvm_err)?;

        self.b.position_at_end(grow);
        let old_len = self.b.build_load(usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let cap = self.b.build_load(usize_ty, cap_field, "").map_err(llvm_err)?.into_int_value();
        let need = self.b.build_int_add(old_len, len, "").map_err(llvm_err)?;
        // A wrapped sum is an allocation that cannot be satisfied.
        let overflow = self.b.build_int_compare(IntPredicate::ULT, need, old_len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(overflow, oom, check_cap).map_err(llvm_err)?;

        self.b.position_at_end(check_cap);
        let fits = self.b.build_int_compare(IntPredicate::ULE, need, cap, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(fits, copy, resize).map_err(llvm_err)?;

        self.b.position_at_end(resize);
        let half = self.b.build_right_shift(cap, usize_ty.const_int(1, false), false, "").map_err(llvm_err)?;
        let extra = self.b.build_int_add(half, usize_ty.const_int(8, false), "").map_err(llvm_err)?;
        let grown_cap = self.b.build_int_add(cap, extra, "").map_err(llvm_err)?;
        let too_small = self.b.build_int_compare(IntPredicate::ULT, grown_cap, need, "").map_err(llvm_err)?;
        let new_cap = self.b.build_select(too_small, need, grown_cap, "").map_err(llvm_err)?.into_int_value();
        let old_ptr = self.b.build_load(ptr_ty, ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let grown = self.call_rt_realloc(old_ptr, new_cap)?;
        self.b.build_unconditional_branch(resized).map_err(llvm_err)?;

        self.b.position_at_end(resized);
        self.b.build_store(ptr_field, grown).map_err(llvm_err)?;
        self.b.build_store(cap_field, new_cap).map_err(llvm_err)?;
        self.b.build_unconditional_branch(copy).map_err(llvm_err)?;

        self.b.position_at_end(oom);
        self.write_const(h.write_all, 2, b"panic: out of memory\n")?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;

        self.b.position_at_end(copy);
        let buf = self.b.build_load(ptr_ty, ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let dest = self.offset(buf, old_len)?;
        self.b.build_memcpy(dest, 1, bytes, 1, len).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.b.build_store(len_field, need).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// A runtime allocation with no recorded site (the runtime itself is allocating).
    fn call_rt_alloc(&mut self, size: IntValue<'ctx>) -> GenResult<PointerValue<'ctx>> {
        let f = self.fn_alloc.expect("the allocator is created before the helpers that allocate");
        let call = self.call(f, &[size.into(), self.ptr_ty.const_null().into(), self.usize_ty.const_zero().into()])?;
        Ok(call.expect("alloc returns a pointer").into_pointer_value())
    }

    /// A runtime free of a block `call_rt_alloc` or `call_rt_realloc` returned.
    fn call_rt_free(&mut self, ptr: PointerValue<'ctx>) -> GenResult<()> {
        let f = self.fn_free.expect("the allocator is created before the helpers that free");
        self.call(f, &[ptr.into()])?;
        Ok(())
    }

    /// A runtime reallocation with no recorded site.
    fn call_rt_realloc(&mut self, ptr: PointerValue<'ctx>, size: IntValue<'ctx>) -> GenResult<PointerValue<'ctx>> {
        let f = self.fn_realloc.expect("the allocator is created before the helpers that reallocate");
        let call = self
            .call(f, &[ptr.into(), size.into(), self.ptr_ty.const_null().into(), self.usize_ty.const_zero().into()])?;
        Ok(call.expect("realloc returns a pointer").into_pointer_value())
    }

    // ----- allocation profiler (`carrot run --profile-alloc`, issue #633) ---------------

    /// Creates the globals and functions for the tracking allocation profiler:
    /// `carrot_rt_prof_alloc`, `carrot_rt_prof_realloc`, `carrot_rt_prof_free`, and `carrot_rt_prof_flush`.
    fn init_alloc_profiler(&mut self) -> GenResult<()> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let lock = self.module.add_global(i32_ty, None, "carrot_rt_prof_lock");
        lock.set_initializer(&i32_ty.const_zero());
        lock.set_linkage(Linkage::Internal);
        let init = self.module.add_global(i32_ty, None, "carrot_rt_prof_init");
        init.set_initializer(&i32_ty.const_zero());
        init.set_linkage(Linkage::Internal);
        let fp = self.module.add_global(ptr_ty, None, "carrot_rt_prof_fp");
        fp.set_initializer(&ptr_ty.const_null());
        fp.set_linkage(Linkage::Internal);

        let prof_open = self.prof_open_fn()?;
        let prof_write_frames = self.prof_write_frames_fn()?;
        let _prof_flush = self.prof_flush_fn()?;
        self.prof_alloc = Some(self.prof_alloc_fn(prof_open, prof_write_frames)?);
        self.prof_realloc = Some(self.prof_realloc_fn(prof_open, prof_write_frames)?);
        self.prof_free = Some(self.prof_free_fn(prof_open)?);
        Ok(())
    }

    fn prof_fwrite_u8(&self, fwrite: FunctionValue<'ctx>, fp: PointerValue<'ctx>, val: u8) -> GenResult<()> {
        let slot = self.b.build_alloca(self.i8(), "prof.u8").map_err(llvm_err)?;
        self.b.build_store(slot, self.i8().const_int(u64::from(val), false)).map_err(llvm_err)?;
        self.call(
            fwrite,
            &[
                slot.into(),
                self.usize_ty.const_int(1, false).into(),
                self.usize_ty.const_int(1, false).into(),
                fp.into(),
            ],
        )?;
        Ok(())
    }

    fn prof_fwrite_u32(
        &self,
        fwrite: FunctionValue<'ctx>,
        fp: PointerValue<'ctx>,
        val: IntValue<'ctx>,
    ) -> GenResult<()> {
        let slot = self.b.build_alloca(self.i32(), "prof.u32").map_err(llvm_err)?;
        self.b.build_store(slot, val).map_err(llvm_err)?;
        self.call(
            fwrite,
            &[
                slot.into(),
                self.usize_ty.const_int(1, false).into(),
                self.usize_ty.const_int(4, false).into(),
                fp.into(),
            ],
        )?;
        Ok(())
    }

    fn prof_fwrite_u64(
        &self,
        fwrite: FunctionValue<'ctx>,
        fp: PointerValue<'ctx>,
        val: IntValue<'ctx>,
    ) -> GenResult<()> {
        let slot = self.b.build_alloca(self.i64(), "prof.u64").map_err(llvm_err)?;
        self.b.build_store(slot, val).map_err(llvm_err)?;
        self.call(
            fwrite,
            &[
                slot.into(),
                self.usize_ty.const_int(1, false).into(),
                self.usize_ty.const_int(8, false).into(),
                fp.into(),
            ],
        )?;
        Ok(())
    }

    fn prof_open_fn(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let getenv = libc(self.module, "getenv", ptr_ty.fn_type(&[ptr_ty.into()], false));
        let fopen = platform::fopen(self.cx, self.module);
        let f = self.function("carrot_rt_prof_open", ptr_ty.fn_type(&[], false));
        let init_g = self.module.get_global("carrot_rt_prof_init").expect("prof_init").as_pointer_value();
        let fp_g = self.module.get_global("carrot_rt_prof_fp").expect("prof_fp").as_pointer_value();
        let initialized = self.b.build_load(i32_ty, init_g, "init").map_err(llvm_err)?.into_int_value();
        let is_init =
            self.b.build_int_compare(IntPredicate::NE, initialized, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let ret_existing = self.block(f, "ret.existing");
        let do_open = self.block(f, "do.open");
        let open_file = self.block(f, "open.file");
        self.b.build_conditional_branch(is_init, ret_existing, do_open).map_err(llvm_err)?;

        self.b.position_at_end(ret_existing);
        let cur = self.b.build_load(ptr_ty, fp_g, "fp").map_err(llvm_err)?.into_pointer_value();
        self.b.build_return(Some(&cur)).map_err(llvm_err)?;

        self.b.position_at_end(do_open);
        self.b.build_store(init_g, i32_ty.const_int(1, false)).map_err(llvm_err)?;
        let env_name = self
            .b
            .build_global_string_ptr("CARROT_ALLOC_PROFILE_OUT", "prof.env")
            .map_err(llvm_err)?
            .as_pointer_value();
        let path = self.call(getenv, &[env_name.into()])?.expect("getenv returns ptr").into_pointer_value();
        let null = self.b.build_is_null(path, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, ret_existing, open_file).map_err(llvm_err)?;

        self.b.position_at_end(open_file);
        let mode = self.b.build_global_string_ptr("wb", "prof.mode").map_err(llvm_err)?.as_pointer_value();
        let opened = self.call(fopen, &[path.into(), mode.into()])?.expect("fopen returns ptr").into_pointer_value();
        self.b.build_store(fp_g, opened).map_err(llvm_err)?;
        self.b.build_return(Some(&opened)).map_err(llvm_err)?;
        Ok(f)
    }

    fn prof_flush_fn(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let fclose = libc(self.module, "fclose", i32_ty.fn_type(&[ptr_ty.into()], false));
        let f = self.function("carrot_rt_prof_flush", self.cx.void_type().fn_type(&[], false));
        let fp_g = self.module.get_global("carrot_rt_prof_fp").expect("prof_fp").as_pointer_value();
        self.lock_global("carrot_rt_prof_lock")?;
        let fp = self.b.build_load(ptr_ty, fp_g, "fp").map_err(llvm_err)?.into_pointer_value();
        let null = self.b.build_is_null(fp, "").map_err(llvm_err)?;
        let close = self.block(f, "close");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(null, done, close).map_err(llvm_err)?;

        self.b.position_at_end(close);
        self.call(fclose, &[fp.into()])?;
        self.b.build_store(fp_g, ptr_ty.const_null()).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.unlock_global("carrot_rt_prof_lock")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    fn prof_write_frames_fn(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, i64_ty, usize_ty, ptr_ty) = (self.i32(), self.i64(), self.usize_ty, self.ptr_ty);
        let fwrite = libc(
            self.module,
            "fwrite",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let frame_info = self.module.get_function("carrot_rt_frame_info").unwrap_or_else(|| {
            self.module.add_function(
                "carrot_rt_frame_info",
                ptr_ty.fn_type(&[i64_ty.into()], false),
                Some(Linkage::External),
            )
        });
        let f = self.function(
            "carrot_rt_prof_write_frames",
            self.cx.void_type().fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let (fp, site, site_len) = (Self::ptr_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));

        // Write `site_len: u32` and `site` bytes.
        let site_len_u32 = self.b.build_int_truncate(site_len, i32_ty, "site.len32").map_err(llvm_err)?;
        self.prof_fwrite_u32(fwrite, fp, site_len_u32)?;
        let site_nonempty =
            self.b.build_int_compare(IntPredicate::NE, site_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let write_site = self.block(f, "write.site");
        let after_site = self.block(f, "after.site");
        self.b.build_conditional_branch(site_nonempty, write_site, after_site).map_err(llvm_err)?;
        self.b.position_at_end(write_site);
        self.call(fwrite, &[site.into(), usize_ty.const_int(1, false).into(), site_len.into(), fp.into()])?;
        self.b.build_unconditional_branch(after_site).map_err(llvm_err)?;
        self.b.position_at_end(after_site);

        // Capture raw stack frames.
        let buf = self.b.build_alloca(ptr_ty.array_type(BACKTRACE_FRAMES), "frames").map_err(llvm_err)?;
        let n = if self.windows {
            let capture = libc(
                self.module,
                "RtlCaptureStackBackTrace",
                self.cx.i16_type().fn_type(&[i32_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
            );
            let raw = self
                .call(
                    capture,
                    &[
                        i32_ty.const_int(3, false).into(),
                        i32_ty.const_int(u64::from(BACKTRACE_FRAMES), false).into(),
                        buf.into(),
                        ptr_ty.const_null().into(),
                    ],
                )?
                .expect("RtlCaptureStackBackTrace returns count")
                .into_int_value();
            self.b.build_int_z_extend(raw, i32_ty, "n").map_err(llvm_err)?
        } else {
            let backtrace = libc(self.module, "backtrace", i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], false));
            self.call(backtrace, &[buf.into(), i32_ty.const_int(u64::from(BACKTRACE_FRAMES), false).into()])?
                .expect("backtrace returns count")
                .into_int_value()
        };

        // Pass 1: symbolize via `carrot_rt_frame_info` and collect non-null entries into `entries`.
        let entries = self.b.build_alloca(ptr_ty.array_type(BACKTRACE_FRAMES), "entries").map_err(llvm_err)?;
        let idx = self.b.build_alloca(i32_ty, "idx").map_err(llvm_err)?;
        let count = self.b.build_alloca(i32_ty, "count").map_err(llvm_err)?;
        let start_idx = if self.windows { i32_ty.const_zero() } else { i32_ty.const_int(3, false) };
        self.b.build_store(idx, start_idx).map_err(llvm_err)?;
        self.b.build_store(count, i32_ty.const_zero()).map_err(llvm_err)?;

        let p1_hdr = self.block(f, "p1.hdr");
        let p1_body = self.block(f, "p1.body");
        let p1_known = self.block(f, "p1.known");
        let p1_next = self.block(f, "p1.next");
        let p2_start = self.block(f, "p2.start");
        self.b.build_unconditional_branch(p1_hdr).map_err(llvm_err)?;

        self.b.position_at_end(p1_hdr);
        let i = self.b.build_load(i32_ty, idx, "i").map_err(llvm_err)?.into_int_value();
        let more = self.b.build_int_compare(IntPredicate::SLT, i, n, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, p1_body, p2_start).map_err(llvm_err)?;

        self.b.position_at_end(p1_body);
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, buf, &[i], "") }.map_err(llvm_err)?;
        let frame = self.b.build_load(ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        let addr = self.b.build_ptr_to_int(frame, i64_ty, "addr").map_err(llvm_err)?;
        let info = self.call(frame_info, &[addr.into()])?.expect("frame_info returns ptr").into_pointer_value();
        let is_null = self.b.build_is_null(info, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_null, p1_next, p1_known).map_err(llvm_err)?;

        self.b.position_at_end(p1_known);
        let c = self.b.build_load(i32_ty, count, "c").map_err(llvm_err)?.into_int_value();
        let dst = unsafe { self.b.build_in_bounds_gep(ptr_ty, entries, &[c], "") }.map_err(llvm_err)?;
        self.b.build_store(dst, info).map_err(llvm_err)?;
        let c1 = self.b.build_int_add(c, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(count, c1).map_err(llvm_err)?;
        let entry_ty = self.frame_entry_ty();
        let stop_ptr = self.b.build_struct_gep(entry_ty, info, 6, "stop.ptr").map_err(llvm_err)?;
        let stop = self.b.build_load(self.cx.bool_type(), stop_ptr, "stop").map_err(llvm_err)?.into_int_value();
        self.b.build_conditional_branch(stop, p2_start, p1_next).map_err(llvm_err)?;

        self.b.position_at_end(p1_next);
        let i1 = self.b.build_int_add(i, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(idx, i1).map_err(llvm_err)?;
        self.b.build_unconditional_branch(p1_hdr).map_err(llvm_err)?;

        // Pass 2: write `count: u32` and each entry's `(name, file, line)`.
        self.b.position_at_end(p2_start);
        let total = self.b.build_load(i32_ty, count, "total").map_err(llvm_err)?.into_int_value();
        self.prof_fwrite_u32(fwrite, fp, total)?;
        self.b.build_store(idx, i32_ty.const_zero()).map_err(llvm_err)?;
        let p2_hdr = self.block(f, "p2.hdr");
        let p2_body = self.block(f, "p2.body");
        let p2_file = self.block(f, "p2.file");
        let p2_after_file = self.block(f, "p2.after_file");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(p2_hdr).map_err(llvm_err)?;

        self.b.position_at_end(p2_hdr);
        let j = self.b.build_load(i32_ty, idx, "j").map_err(llvm_err)?.into_int_value();
        let more2 = self.b.build_int_compare(IntPredicate::SLT, j, total, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more2, p2_body, done).map_err(llvm_err)?;

        self.b.position_at_end(p2_body);
        let eslot = unsafe { self.b.build_in_bounds_gep(ptr_ty, entries, &[j], "") }.map_err(llvm_err)?;
        let info = self.b.build_load(ptr_ty, eslot, "info").map_err(llvm_err)?.into_pointer_value();
        let name_ptr_p = self.b.build_struct_gep(entry_ty, info, 1, "").map_err(llvm_err)?;
        let name_len_p = self.b.build_struct_gep(entry_ty, info, 2, "").map_err(llvm_err)?;
        let file_ptr_p = self.b.build_struct_gep(entry_ty, info, 3, "").map_err(llvm_err)?;
        let file_len_p = self.b.build_struct_gep(entry_ty, info, 4, "").map_err(llvm_err)?;
        let line_p = self.b.build_struct_gep(entry_ty, info, 5, "").map_err(llvm_err)?;
        let name_ptr = self.b.build_load(ptr_ty, name_ptr_p, "").map_err(llvm_err)?.into_pointer_value();
        let name_len = self.b.build_load(usize_ty, name_len_p, "").map_err(llvm_err)?.into_int_value();
        let file_ptr = self.b.build_load(ptr_ty, file_ptr_p, "").map_err(llvm_err)?.into_pointer_value();
        let file_len = self.b.build_load(usize_ty, file_len_p, "").map_err(llvm_err)?.into_int_value();
        let line = self.b.build_load(i32_ty, line_p, "").map_err(llvm_err)?.into_int_value();

        let name_len32 = self.b.build_int_truncate(name_len, i32_ty, "").map_err(llvm_err)?;
        self.prof_fwrite_u32(fwrite, fp, name_len32)?;
        self.call(fwrite, &[name_ptr.into(), usize_ty.const_int(1, false).into(), name_len.into(), fp.into()])?;

        let file_len32 = self.b.build_int_truncate(file_len, i32_ty, "").map_err(llvm_err)?;
        self.prof_fwrite_u32(fwrite, fp, file_len32)?;
        let has_file =
            self.b.build_int_compare(IntPredicate::NE, file_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(has_file, p2_file, p2_after_file).map_err(llvm_err)?;

        self.b.position_at_end(p2_file);
        self.call(fwrite, &[file_ptr.into(), usize_ty.const_int(1, false).into(), file_len.into(), fp.into()])?;
        self.b.build_unconditional_branch(p2_after_file).map_err(llvm_err)?;

        self.b.position_at_end(p2_after_file);
        self.prof_fwrite_u32(fwrite, fp, line)?;
        let j1 = self.b.build_int_add(j, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(idx, j1).map_err(llvm_err)?;
        self.b.build_unconditional_branch(p2_hdr).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    fn prof_alloc_fn(
        &mut self,
        prof_open: FunctionValue<'ctx>,
        prof_write_frames: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, i64_ty, ptr_ty) = (self.usize_ty, self.i64(), self.ptr_ty);
        let fwrite = libc(
            self.module,
            "fwrite",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let f = self.function(
            "carrot_rt_prof_alloc",
            self.cx.void_type().fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let (ptr, size, site, site_len) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        self.lock_global("carrot_rt_prof_lock")?;
        let fp = self.call(prof_open, &[])?.expect("prof_open returns ptr").into_pointer_value();
        let null = self.b.build_is_null(fp, "").map_err(llvm_err)?;
        let record = self.block(f, "record");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(null, done, record).map_err(llvm_err)?;

        self.b.position_at_end(record);
        self.prof_fwrite_u8(fwrite, fp, 1)?;
        let ptr_u64 = self.b.build_ptr_to_int(ptr, i64_ty, "").map_err(llvm_err)?;
        let size_u64 = self.b.build_int_z_extend(size, i64_ty, "").map_err(llvm_err)?;
        self.prof_fwrite_u64(fwrite, fp, ptr_u64)?;
        self.prof_fwrite_u64(fwrite, fp, size_u64)?;
        self.call(prof_write_frames, &[fp.into(), site.into(), site_len.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.unlock_global("carrot_rt_prof_lock")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    fn prof_realloc_fn(
        &mut self,
        prof_open: FunctionValue<'ctx>,
        prof_write_frames: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, i64_ty, ptr_ty) = (self.usize_ty, self.i64(), self.ptr_ty);
        let fwrite = libc(
            self.module,
            "fwrite",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let f = self.function(
            "carrot_rt_prof_realloc",
            self.cx
                .void_type()
                .fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let (old_ptr, new_ptr, size, site, site_len) = (
            Self::ptr_param(f, 0),
            Self::ptr_param(f, 1),
            Self::int_param(f, 2),
            Self::ptr_param(f, 3),
            Self::int_param(f, 4),
        );
        self.lock_global("carrot_rt_prof_lock")?;
        let fp = self.call(prof_open, &[])?.expect("prof_open returns ptr").into_pointer_value();
        let null = self.b.build_is_null(fp, "").map_err(llvm_err)?;
        let record = self.block(f, "record");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(null, done, record).map_err(llvm_err)?;

        self.b.position_at_end(record);
        self.prof_fwrite_u8(fwrite, fp, 2)?;
        let old_u64 = self.b.build_ptr_to_int(old_ptr, i64_ty, "").map_err(llvm_err)?;
        let new_u64 = self.b.build_ptr_to_int(new_ptr, i64_ty, "").map_err(llvm_err)?;
        let size_u64 = self.b.build_int_z_extend(size, i64_ty, "").map_err(llvm_err)?;
        self.prof_fwrite_u64(fwrite, fp, old_u64)?;
        self.prof_fwrite_u64(fwrite, fp, new_u64)?;
        self.prof_fwrite_u64(fwrite, fp, size_u64)?;
        self.call(prof_write_frames, &[fp.into(), site.into(), site_len.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.unlock_global("carrot_rt_prof_lock")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    fn prof_free_fn(&mut self, prof_open: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, i64_ty, ptr_ty) = (self.usize_ty, self.i64(), self.ptr_ty);
        let fwrite = libc(
            self.module,
            "fwrite",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let f = self.function("carrot_rt_prof_free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let ptr = Self::ptr_param(f, 0);
        let ptr_null = self.b.build_is_null(ptr, "").map_err(llvm_err)?;
        let ret_null = self.block(f, "ret.null");
        let work = self.block(f, "work");
        let record = self.block(f, "record");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(ptr_null, ret_null, work).map_err(llvm_err)?;

        self.b.position_at_end(ret_null);
        self.b.build_return(None).map_err(llvm_err)?;

        self.b.position_at_end(work);
        self.lock_global("carrot_rt_prof_lock")?;
        let fp = self.call(prof_open, &[])?.expect("prof_open returns ptr").into_pointer_value();
        let null = self.b.build_is_null(fp, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, done, record).map_err(llvm_err)?;

        self.b.position_at_end(record);
        self.prof_fwrite_u8(fwrite, fp, 3)?;
        let ptr_u64 = self.b.build_ptr_to_int(ptr, i64_ty, "").map_err(llvm_err)?;
        self.prof_fwrite_u64(fwrite, fp, ptr_u64)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.unlock_global("carrot_rt_prof_lock")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `alloc(size, site, site_len)`: a block of at least one byte for `Heap<T>`, a container, a `Shared<T>`, a
    /// box, or a `String`, or a panic. In a test build the checking allocator records the block and its source
    /// site, so `free` can detect a double free and the test can report a leak (`spec/allocators.md`, AL9).
    fn heap_alloc(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        self.heap_alloc_fn("carrot_rt_alloc", h, false)
    }

    /// The allocation under `name`. A `fallible` one returns null when the system has no block to give, and its
    /// caller decides; the other one panics with `panic: out of memory`.
    fn heap_alloc_fn(&mut self, name: &str, h: &BaseHelpers<'ctx>, fallible: bool) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i64());
        let malloc = self
            .module
            .get_function("carrot_rt_small_alloc")
            .unwrap_or_else(|| libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false)));
        let f = self.function(name, ptr_ty.fn_type(&[usize_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let (size, site, site_len) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let zero = self.b.build_int_compare(IntPredicate::EQ, size, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let size =
            self.b.build_select(zero, usize_ty.const_int(1, false), size, "").map_err(llvm_err)?.into_int_value();
        let total = if self.checking {
            self.b.build_int_add(size, usize_ty.const_int(HEADER, false), "alloc.total").map_err(llvm_err)?
        } else {
            size
        };
        // A wrapped size cannot be allocated.
        let wrap = self.b.build_int_compare(IntPredicate::ULT, total, size, "").map_err(llvm_err)?;
        let oom = self.block(f, "oom");
        let take = self.block(f, "alloc");
        let init = self.block(f, "init");
        let done = self.block(f, "done");
        self.b.build_conditional_branch(wrap, oom, take).map_err(llvm_err)?;
        self.b.position_at_end(take);
        let p = self.call_libc_alloc(malloc, &[total.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let null = self.b.build_is_null(p, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, oom, init).map_err(llvm_err)?;

        self.b.position_at_end(init);
        let data = if self.checking {
            // The header is `{ next: ptr, size: usize, site: ptr, site_len: usize, magic: i64, prev_ptr: ptr }`.
            // `prev_ptr` points to the pointer slot that holds this header (`&carrot_rt_live` or `&prev.next`), so
            // unlinking on free/untrack is O(1). Tasks allocate from several threads, so updates hold the lock.
            let live = self.module.get_global("carrot_rt_live").expect("the live list exists").as_pointer_value();
            self.lock_global("carrot_rt_live_lock")?;
            let head = self.b.build_load(ptr_ty, live, "live.head").map_err(llvm_err)?.into_pointer_value();
            self.b.build_store(p, head).map_err(llvm_err)?;
            let size_at = self.offset(p, usize_ty.const_int(8, false))?;
            self.b.build_store(size_at, size).map_err(llvm_err)?;
            let site_at = self.offset(p, usize_ty.const_int(16, false))?;
            self.b.build_store(site_at, site).map_err(llvm_err)?;
            let len_at = self.offset(p, usize_ty.const_int(24, false))?;
            self.b.build_store(len_at, site_len).map_err(llvm_err)?;
            let magic_at = self.offset(p, usize_ty.const_int(32, false))?;
            self.b.build_store(magic_at, i64_ty.const_int(MAGIC, false)).map_err(llvm_err)?;
            let prev_ptr_at = self.offset(p, usize_ty.const_int(40, false))?;
            self.b.build_store(prev_ptr_at, live).map_err(llvm_err)?;
            let head_null = self.b.build_is_null(head, "").map_err(llvm_err)?;
            let fix_head = self.block(f, "init.fix_head");
            let after_head = self.block(f, "init.after_head");
            self.b.build_conditional_branch(head_null, after_head, fix_head).map_err(llvm_err)?;
            self.b.position_at_end(fix_head);
            let head_prev_at = self.offset(head, usize_ty.const_int(40, false))?;
            self.b.build_store(head_prev_at, p).map_err(llvm_err)?;
            self.b.build_unconditional_branch(after_head).map_err(llvm_err)?;
            self.b.position_at_end(after_head);
            self.b.build_store(live, p).map_err(llvm_err)?;
            // Every block counts, including the fresh block of a reallocation, for `__alloc_count()`.
            let count = self.module.get_global("carrot_rt_alloc_count").expect("the count exists").as_pointer_value();
            let n = self.b.build_load(i64_ty, count, "alloc.count").map_err(llvm_err)?.into_int_value();
            let n = self.b.build_int_add(n, i64_ty.const_int(1, false), "").map_err(llvm_err)?;
            self.b.build_store(count, n).map_err(llvm_err)?;
            self.unlock_global("carrot_rt_live_lock")?;
            self.offset(p, usize_ty.const_int(HEADER, false))?
        } else {
            if let Some(prof) = self.prof_alloc {
                self.call(prof, &[p.into(), size.into(), site.into(), site_len.into()])?;
            }
            p
        };
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(oom);
        if fallible {
            self.b.build_return(Some(&ptr_ty.const_null())).map_err(llvm_err)?;
        } else {
            self.write_const(h.write_all, 2, b"panic: out of memory\n")?;
            self.call(h.print_backtrace, &[])?;
            self.call(h.die, &[])?;
            self.b.build_unreachable().map_err(llvm_err)?;
        }
        self.b.position_at_end(done);
        self.b.build_return(Some(&data)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `free(ptr)`: releases an allocation. In a test build it checks the header first, reports a double free or
    /// a pointer that the allocator did not hand out, and unlinks the block from the live list.
    fn heap_free(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i64());
        let void = self.cx.void_type();
        let libc_free = libc(self.module, "free", void.fn_type(&[ptr_ty.into()], false));
        let f = self.function("carrot_rt_free", void.fn_type(&[ptr_ty.into()], false));
        let ptr = Self::ptr_param(f, 0);
        if !self.checking {
            if let Some(prof) = self.prof_free {
                self.call(prof, &[ptr.into()])?;
            }
            self.call(libc_free, &[ptr.into()])?;
            self.b.build_return(None).map_err(llvm_err)?;
            return Ok(f);
        }
        let done = self.block(f, "done");
        let check = self.block(f, "check");
        let unlink = self.block(f, "unlink");
        let untracked_check = self.block(f, "untracked.check");
        let untracked = self.block(f, "untracked");
        let bad = self.block(f, "bad");
        let fix_next = self.block(f, "fix_next");
        let finish_unlink = self.block(f, "finish_unlink");
        let null = self.b.build_is_null(ptr, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, done, check).map_err(llvm_err)?;

        self.b.position_at_end(check);
        let negative =
            self.b.build_int_sub(usize_ty.const_zero(), usize_ty.const_int(HEADER, false), "").map_err(llvm_err)?;
        let header = self.offset(ptr, negative)?;
        let magic_at = self.offset(header, usize_ty.const_int(32, false))?;
        let magic = self.b.build_load(i64_ty, magic_at, "magic").map_err(llvm_err)?.into_int_value();
        let ok =
            self.b.build_int_compare(IntPredicate::EQ, magic, i64_ty.const_int(MAGIC, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, unlink, untracked_check).map_err(llvm_err)?;

        self.b.position_at_end(untracked_check);
        let is_untracked = self
            .b
            .build_int_compare(IntPredicate::EQ, magic, i64_ty.const_int(UNTRACKED_MAGIC, false), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(is_untracked, untracked, bad).map_err(llvm_err)?;

        self.b.position_at_end(untracked);
        self.b.build_store(magic_at, i64_ty.const_zero()).map_err(llvm_err)?;
        self.call(libc_free, &[header.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(bad);
        self.write_const(
            h.write_all,
            2,
            b"panic: invalid free (double free or a pointer the allocator did not give out)\n",
        )?;
        self.call(h.print_backtrace, &[])?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;

        self.b.position_at_end(unlink);
        self.lock_global("carrot_rt_live_lock")?;
        let next = self.b.build_load(ptr_ty, header, "").map_err(llvm_err)?.into_pointer_value();
        let prev_ptr_at = self.offset(header, usize_ty.const_int(40, false))?;
        let prev_ptr = self.b.build_load(ptr_ty, prev_ptr_at, "").map_err(llvm_err)?.into_pointer_value();
        self.b.build_store(prev_ptr, next).map_err(llvm_err)?;
        let next_null = self.b.build_is_null(next, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(next_null, finish_unlink, fix_next).map_err(llvm_err)?;

        self.b.position_at_end(fix_next);
        let next_prev_at = self.offset(next, usize_ty.const_int(40, false))?;
        self.b.build_store(next_prev_at, prev_ptr).map_err(llvm_err)?;
        self.b.build_unconditional_branch(finish_unlink).map_err(llvm_err)?;

        self.b.position_at_end(finish_unlink);
        self.b.build_store(magic_at, i64_ty.const_zero()).map_err(llvm_err)?;
        self.unlock_global("carrot_rt_live_lock")?;
        self.call(libc_free, &[header.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `untrack(ptr)`: unlinks a live block from the list the leak check reads and marks it, so it is freed later as
    /// usual but never reported. Only built for a test build.
    /// `alloc_count() -> u64`: the number of blocks the checking allocator has handed out, read under the live
    /// list's lock so a count taken while tasks allocate is a value some allocation left behind.
    fn heap_alloc_count(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let i64_ty = self.i64();
        let f = self.function("carrot_rt_alloc_count_get", i64_ty.fn_type(&[], false));
        let count = self.module.get_global("carrot_rt_alloc_count").expect("the count exists").as_pointer_value();
        self.lock_global("carrot_rt_live_lock")?;
        let n = self.b.build_load(i64_ty, count, "alloc.count").map_err(llvm_err)?;
        self.unlock_global("carrot_rt_live_lock")?;
        self.b.build_return(Some(&n)).map_err(llvm_err)?;
        Ok(f)
    }

    fn heap_untrack(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i64());
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_untrack", void.fn_type(&[ptr_ty.into()], false));
        let ptr = Self::ptr_param(f, 0);
        let unlink = self.block(f, "unlink");
        let fix_next = self.block(f, "fix_next");
        let mark = self.block(f, "mark");
        let done = self.block(f, "done");
        // A closure that captures nothing has no record.
        let tracked = self.block(f, "tracked");
        let nothing = self.block(f, "nothing");
        let is_null = self.b.build_is_null(ptr, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_null, nothing, tracked).map_err(llvm_err)?;
        self.b.position_at_end(nothing);
        self.b.build_return(None).map_err(llvm_err)?;
        self.b.position_at_end(tracked);
        let negative =
            self.b.build_int_sub(usize_ty.const_zero(), usize_ty.const_int(HEADER, false), "").map_err(llvm_err)?;
        let header = self.offset(ptr, negative)?;
        self.lock_global("carrot_rt_live_lock")?;
        let magic_at = self.offset(header, usize_ty.const_int(32, false))?;
        let magic = self.b.build_load(i64_ty, magic_at, "magic").map_err(llvm_err)?.into_int_value();
        let is_live =
            self.b.build_int_compare(IntPredicate::EQ, magic, i64_ty.const_int(MAGIC, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_live, unlink, done).map_err(llvm_err)?;

        self.b.position_at_end(unlink);
        let next = self.b.build_load(ptr_ty, header, "").map_err(llvm_err)?.into_pointer_value();
        let prev_ptr_at = self.offset(header, usize_ty.const_int(40, false))?;
        let prev_ptr = self.b.build_load(ptr_ty, prev_ptr_at, "").map_err(llvm_err)?.into_pointer_value();
        self.b.build_store(prev_ptr, next).map_err(llvm_err)?;
        let next_null = self.b.build_is_null(next, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(next_null, mark, fix_next).map_err(llvm_err)?;

        self.b.position_at_end(fix_next);
        let next_prev_at = self.offset(next, usize_ty.const_int(40, false))?;
        self.b.build_store(next_prev_at, prev_ptr).map_err(llvm_err)?;
        self.b.build_unconditional_branch(mark).map_err(llvm_err)?;

        self.b.position_at_end(mark);
        self.b.build_store(magic_at, i64_ty.const_int(UNTRACKED_MAGIC, false)).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.unlock_global("carrot_rt_live_lock")?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `realloc(ptr, size, site, site_len) -> ptr`: resizes an allocation, panicking when it fails. A `fallible`
    /// one (`carrot_rt_try_realloc`, `spec/allocators.md`, AL11) returns null instead, and the block it was given
    /// stays valid. In a test build the new block is recorded and the old one released through the checking
    /// allocator; `alloc` is the allocation that makes the new block (the fallible one for `fallible`).
    fn heap_realloc(
        &mut self,
        h: &BaseHelpers<'ctx>,
        alloc: FunctionValue<'ctx>,
        free: FunctionValue<'ctx>,
        fallible: bool,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let libc_realloc = libc(self.module, "realloc", ptr_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let name = if fallible { "carrot_rt_try_realloc" } else { "carrot_rt_realloc" };
        let f = self
            .function(name, ptr_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let (ptr, size, site, site_len) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let zero = self.b.build_int_compare(IntPredicate::EQ, size, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let size =
            self.b.build_select(zero, usize_ty.const_int(1, false), size, "").map_err(llvm_err)?.into_int_value();
        if !self.checking {
            let p = self
                .call_libc_alloc(libc_realloc, &[ptr.into(), size.into()])?
                .expect("realloc returns a pointer")
                .into_pointer_value();
            let null = self.b.build_is_null(p, "").map_err(llvm_err)?;
            let oom = self.block(f, "oom");
            let done = self.block(f, "done");
            self.b.build_conditional_branch(null, oom, done).map_err(llvm_err)?;
            self.b.position_at_end(oom);
            if fallible {
                self.b.build_return(Some(&ptr_ty.const_null())).map_err(llvm_err)?;
            } else {
                self.write_const(h.write_all, 2, b"panic: out of memory\n")?;
                self.call(h.print_backtrace, &[])?;
                self.call(h.die, &[])?;
                self.b.build_unreachable().map_err(llvm_err)?;
            }
            self.b.position_at_end(done);
            if let Some(prof) = self.prof_realloc {
                self.call(prof, &[ptr.into(), p.into(), size.into(), site.into(), site_len.into()])?;
            }
            self.b.build_return(Some(&p)).map_err(llvm_err)?;
            return Ok(f);
        }
        // The checking path: a fresh tracked block, a copy of the smaller size, and a tracked free of the old. A
        // refused new block leaves the old one valid and not freed.
        let fresh = self.block(f, "fresh");
        let grow = self.block(f, "grow");
        let copy = self.block(f, "copy");
        let done = self.block(f, "done");
        let null = self.b.build_is_null(ptr, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, fresh, grow).map_err(llvm_err)?;
        self.b.position_at_end(fresh);
        let newp = self
            .call(alloc, &[size.into(), site.into(), site_len.into()])?
            .expect("alloc returns a pointer")
            .into_pointer_value();
        let fresh_end = self.b.get_insert_block().expect("positioned");
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(grow);
        let negative =
            self.b.build_int_sub(usize_ty.const_zero(), usize_ty.const_int(HEADER, false), "").map_err(llvm_err)?;
        let header = self.offset(ptr, negative)?;
        let old_at = self.offset(header, usize_ty.const_int(8, false))?;
        let old = self.b.build_load(usize_ty, old_at, "old.size").map_err(llvm_err)?.into_int_value();
        let newp2 = self
            .call(alloc, &[size.into(), site.into(), site_len.into()])?
            .expect("alloc returns a pointer")
            .into_pointer_value();
        // A fallible allocation can refuse the new block; the old one then stays as it was.
        let refused = if fallible { Some(self.block(f, "refused")) } else { None };
        match refused {
            Some(refused) => {
                let none = self.b.build_is_null(newp2, "").map_err(llvm_err)?;
                self.b.build_conditional_branch(none, refused, copy).map_err(llvm_err)?;
            }
            None => {
                self.b.build_unconditional_branch(copy).map_err(llvm_err)?;
            }
        }

        self.b.position_at_end(copy);
        let take = self
            .b
            .build_select(self.b.build_int_compare(IntPredicate::ULT, old, size, "").map_err(llvm_err)?, old, size, "")
            .map_err(llvm_err)?
            .into_int_value();
        self.b.build_memcpy(newp2, 1, ptr, 1, take).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.call(free, &[ptr.into()])?;
        let copy_end = self.b.get_insert_block().expect("positioned");
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        let null_ptr = ptr_ty.const_null();
        let refused_end = match refused {
            Some(refused) => {
                self.b.position_at_end(refused);
                self.b.build_unconditional_branch(done).map_err(llvm_err)?;
                Some(refused)
            }
            None => None,
        };

        self.b.position_at_end(done);
        let out = self.b.build_phi(ptr_ty, "realloc.out").map_err(llvm_err)?;
        match refused_end {
            Some(refused) => out.add_incoming(&[(&newp, fresh_end), (&newp2, copy_end), (&null_ptr, refused)]),
            None => out.add_incoming(&[(&newp, fresh_end), (&newp2, copy_end)]),
        }
        self.b.build_return(Some(&out.as_basic_value())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `() -> i32`: reports the allocations still live, with the site each was made at, and returns 1 when there
    /// are any (`spec/allocators.md`, AL9). A `carrot test` build calls this after a test that passed.
    fn leak_check(&mut self, h: &BaseHelpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let f = self.function("carrot_rt_leak_check", i32_ty.fn_type(&[], false));
        let live = self.module.get_global("carrot_rt_live").expect("the live list exists").as_pointer_value();
        let count = self.b.build_alloca(usize_ty, "leak.count").map_err(llvm_err)?;
        let bytes = self.b.build_alloca(usize_ty, "leak.bytes").map_err(llvm_err)?;
        let cur = self.b.build_alloca(ptr_ty, "leak.cur").map_err(llvm_err)?;
        self.b.build_store(count, usize_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_store(bytes, usize_ty.const_zero()).map_err(llvm_err)?;
        let head = self.b.build_load(ptr_ty, live, "").map_err(llvm_err)?;
        self.b.build_store(cur, head).map_err(llvm_err)?;
        let cond = self.block(f, "leak.cond");
        let body = self.block(f, "leak.body");
        let end = self.block(f, "leak.end");
        let none = self.block(f, "leak.none");
        let report = self.block(f, "leak.report");
        self.b.build_unconditional_branch(cond).map_err(llvm_err)?;
        self.b.position_at_end(cond);
        let c = self.b.build_load(ptr_ty, cur, "").map_err(llvm_err)?.into_pointer_value();
        let done = self.b.build_is_null(c, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(done, end, body).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let n = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
        let one_more = self.b.build_int_add(n, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(count, one_more).map_err(llvm_err)?;
        let size_at = self.offset(c, usize_ty.const_int(8, false))?;
        let size = self.b.build_load(usize_ty, size_at, "").map_err(llvm_err)?.into_int_value();
        let b = self.b.build_load(usize_ty, bytes, "").map_err(llvm_err)?.into_int_value();
        self.b.build_store(bytes, self.b.build_int_add(b, size, "").map_err(llvm_err)?).map_err(llvm_err)?;
        let next = self.b.build_load(ptr_ty, c, "").map_err(llvm_err)?;
        self.b.build_store(cur, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(cond).map_err(llvm_err)?;

        self.b.position_at_end(end);
        let n = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
        let empty = self.b.build_int_compare(IntPredicate::EQ, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, none, report).map_err(llvm_err)?;

        self.b.position_at_end(none);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

        self.b.position_at_end(report);
        self.write_const(h.write_all, 2, b"test leak: ")?;
        let n = self.b.build_int_z_extend_or_bit_cast(n, self.i64(), "leak.count.wide").map_err(llvm_err)?;
        self.call(h.write_u64, &[i32_ty.const_int(2, false).into(), n.into()])?;
        self.write_const(h.write_all, 2, b" allocation(s) leaked, ")?;
        let b = self.b.build_load(usize_ty, bytes, "").map_err(llvm_err)?.into_int_value();
        let b = self.b.build_int_z_extend_or_bit_cast(b, self.i64(), "leak.bytes.wide").map_err(llvm_err)?;
        self.call(h.write_u64, &[i32_ty.const_int(2, false).into(), b.into()])?;
        self.write_const(h.write_all, 2, b" byte(s)\n")?;
        // One line per leaked block, with the site the compiler recorded.
        let head = self.b.build_load(ptr_ty, live, "").map_err(llvm_err)?;
        self.b.build_store(cur, head).map_err(llvm_err)?;
        let each = self.block(f, "leak.each");
        let each_site = self.block(f, "leak.each.site");
        let each_runtime = self.block(f, "leak.each.runtime");
        let each_after = self.block(f, "leak.each.after");
        let each_end = self.block(f, "leak.each.end");
        let leaked = self.block(f, "leak.each.leaked");
        self.b.build_unconditional_branch(each).map_err(llvm_err)?;
        self.b.position_at_end(each);
        let c = self.b.build_load(ptr_ty, cur, "").map_err(llvm_err)?.into_pointer_value();
        let done = self.b.build_is_null(c, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(done, each_end, leaked).map_err(llvm_err)?;
        self.b.position_at_end(leaked);
        self.write_const(h.write_all, 2, b"  allocated at ")?;
        let site_at = self.offset(c, usize_ty.const_int(16, false))?;
        let site = self.b.build_load(ptr_ty, site_at, "").map_err(llvm_err)?.into_pointer_value();
        let len_at = self.offset(c, usize_ty.const_int(24, false))?;
        let len = self.b.build_load(usize_ty, len_at, "").map_err(llvm_err)?.into_int_value();
        let has_site = self.b.build_int_compare(IntPredicate::NE, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(has_site, each_site, each_runtime).map_err(llvm_err)?;
        self.b.position_at_end(each_site);
        self.call(h.write_all, &[i32_ty.const_int(2, false).into(), site.into(), len.into()])?;
        self.b.build_unconditional_branch(each_after).map_err(llvm_err)?;
        self.b.position_at_end(each_runtime);
        self.write_const(h.write_all, 2, b"<runtime>")?;
        self.b.build_unconditional_branch(each_after).map_err(llvm_err)?;
        self.b.position_at_end(each_after);
        self.write_const(h.write_all, 2, b"\n")?;
        let next = self.b.build_load(ptr_ty, c, "").map_err(llvm_err)?;
        self.b.build_store(cur, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(each).map_err(llvm_err)?;

        self.b.position_at_end(each_end);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_to_string(ptr, len: usize, out: *String)`
    fn str_to_string(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let void = self.cx.void_type();
        let f = self
            .function("carrot_rt_str_to_string", void.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false));
        let args = [Self::ptr_param(f, 2).into(), Self::ptr_param(f, 0).into(), Self::int_param(f, 1).into()];
        self.call(h.alloc_string, &args)?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `i64_to_string(v: i64, out: *String)` (`signed`) or `u64_to_string(v: i64, out: *String)`.
    fn int_to_string(&mut self, h: &Helpers<'ctx>, signed: bool) -> GenResult<FunctionValue<'ctx>> {
        let i64_ty = self.i64();
        let void = self.cx.void_type();
        let name = if signed { "carrot_rt_i64_to_string" } else { "carrot_rt_u64_to_string" };
        let f = self.function(name, void.fn_type(&[i64_ty.into(), self.ptr_ty.into()], false));
        let buf = self.buffer(24)?;
        let end = self.offset(buf, self.usize_ty.const_int(24, false))?;
        let v = Self::int_param(f, 0);
        let mut start;
        if signed {
            // Negate in unsigned arithmetic, so that i64::MIN works.
            let neg = self.b.build_int_compare(IntPredicate::SLT, v, i64_ty.const_zero(), "").map_err(llvm_err)?;
            let minus_v = self.b.build_int_sub(i64_ty.const_zero(), v, "").map_err(llvm_err)?;
            let u = self.b.build_select(neg, minus_v, v, "").map_err(llvm_err)?;
            start =
                self.call(h.digits, &[u.into(), end.into()])?.expect("digits returns a pointer").into_pointer_value();
            // At most 20 digits fit in the 24-byte buffer, so there is always room for the sign.
            let sign = self.offset(start, self.usize_ty.const_all_ones())?;
            self.b.build_store(sign, self.i8().const_int(u64::from(b'-'), false)).map_err(llvm_err)?;
            start = self.b.build_select(neg, sign, start, "").map_err(llvm_err)?.into_pointer_value();
        } else {
            start =
                self.call(h.digits, &[v.into(), end.into()])?.expect("digits returns a pointer").into_pointer_value();
        }
        let len = self.distance(start, end)?;
        self.call(h.alloc_string, &[Self::ptr_param(f, 1).into(), start.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `divrem(n, d, rem) -> quotient` for 128-bit integers (`signed` for `i128`, else `u128`): the quotient, with
    /// the remainder stored to `rem`. The division is shift and subtract, one quotient bit at a time, so the module
    /// needs no `__udivti3` from a compiler runtime, which the MSVC link does not have (`spec/int128.md`, I128-3).
    fn divrem128(&mut self, signed: bool) -> GenResult<FunctionValue<'ctx>> {
        let unsigned = self.divrem128_unsigned()?;
        if !signed {
            return Ok(unsigned);
        }
        // The signed routine divides the magnitudes. The quotient is negative when the signs differ, and the
        // remainder takes the sign of the dividend.
        let i128_ty = self.cx.i128_type();
        let f = self.function(
            "carrot_rt_sdivrem128",
            i128_ty.fn_type(&[i128_ty.into(), i128_ty.into(), self.ptr_ty.into()], false),
        );
        let (n, d, rem) = (Self::int_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let zero = i128_ty.const_zero();
        let neg_n = self.b.build_int_compare(IntPredicate::SLT, n, zero, "").map_err(llvm_err)?;
        let neg_d = self.b.build_int_compare(IntPredicate::SLT, d, zero, "").map_err(llvm_err)?;
        let minus_n = self.b.build_int_sub(zero, n, "").map_err(llvm_err)?;
        let minus_d = self.b.build_int_sub(zero, d, "").map_err(llvm_err)?;
        let abs_n = self.b.build_select(neg_n, minus_n, n, "").map_err(llvm_err)?.into_int_value();
        let abs_d = self.b.build_select(neg_d, minus_d, d, "").map_err(llvm_err)?.into_int_value();
        let rem_slot = self.b.build_alloca(i128_ty, "rem").map_err(llvm_err)?;
        let q = self
            .call(unsigned, &[abs_n.into(), abs_d.into(), rem_slot.into()])?
            .expect("divrem returns a quotient")
            .into_int_value();
        let r = self.b.build_load(i128_ty, rem_slot, "").map_err(llvm_err)?.into_int_value();
        let signs_differ = self.b.build_xor(neg_n, neg_d, "").map_err(llvm_err)?;
        let minus_q = self.b.build_int_sub(zero, q, "").map_err(llvm_err)?;
        let quotient = self.b.build_select(signs_differ, minus_q, q, "").map_err(llvm_err)?;
        let minus_r = self.b.build_int_sub(zero, r, "").map_err(llvm_err)?;
        let remainder = self.b.build_select(neg_n, minus_r, r, "").map_err(llvm_err)?;
        self.b.build_store(rem, remainder).map_err(llvm_err)?;
        self.b.build_return(Some(&quotient)).map_err(llvm_err)?;
        Ok(f)
    }

    /// The unsigned routine behind `divrem128`: `udivrem(n, d, rem) -> n / d`, with `n % d` stored to `rem`.
    fn divrem128_unsigned(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let i128_ty = self.cx.i128_type();
        let i64_ty = self.i64();
        let i32_ty = self.i32();
        let f = self.function(
            "carrot_rt_udivrem128",
            i128_ty.fn_type(&[i128_ty.into(), i128_ty.into(), self.ptr_ty.into()], false),
        );
        let (n, d, rem) = (Self::int_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let small = self.block(f, "small");
        let wide = self.block(f, "wide");
        let lp = self.block(f, "bit");
        let done = self.block(f, "done");
        // Both operands below 2^64: one 64-bit division does it.
        let high = self.b.build_or(n, d, "").map_err(llvm_err)?;
        let high = self.b.build_right_shift(high, i128_ty.const_int(64, false), false, "").map_err(llvm_err)?;
        let fits = self.b.build_int_compare(IntPredicate::EQ, high, i128_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(fits, small, wide).map_err(llvm_err)?;

        self.b.position_at_end(small);
        let n64 = self.b.build_int_truncate(n, i64_ty, "").map_err(llvm_err)?;
        let d64 = self.b.build_int_truncate(d, i64_ty, "").map_err(llvm_err)?;
        let q64 = self.b.build_int_unsigned_div(n64, d64, "").map_err(llvm_err)?;
        let r64 = self.b.build_int_unsigned_rem(n64, d64, "").map_err(llvm_err)?;
        let q_small = self.b.build_int_z_extend(q64, i128_ty, "").map_err(llvm_err)?;
        let r_small = self.b.build_int_z_extend(r64, i128_ty, "").map_err(llvm_err)?;
        self.b.build_store(rem, r_small).map_err(llvm_err)?;
        self.b.build_return(Some(&q_small)).map_err(llvm_err)?;

        // The long division, from the top bit of `n` down. The next bit joins the remainder, and the quotient
        // gets a 1 bit when the remainder reaches `d`. The shifted remainder can need 129 bits: the bit that the
        // shift loses is kept as `carry`, and then the wrapped subtraction is still the exact result, because
        // the true result is below `d`.
        self.b.position_at_end(wide);
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let left = self.b.build_phi(i32_ty, "left").map_err(llvm_err)?;
        let q = self.b.build_phi(i128_ty, "q").map_err(llvm_err)?;
        let r = self.b.build_phi(i128_ty, "r").map_err(llvm_err)?;
        let left_v = left.as_basic_value().into_int_value();
        let q_v = q.as_basic_value().into_int_value();
        let r_v = r.as_basic_value().into_int_value();
        let bit_index = self.b.build_int_sub(left_v, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let index = self.b.build_int_z_extend(bit_index, i128_ty, "").map_err(llvm_err)?;
        let shifted_n = self.b.build_right_shift(n, index, false, "").map_err(llvm_err)?;
        let bit = self.b.build_and(shifted_n, i128_ty.const_int(1, false), "").map_err(llvm_err)?;
        let carry = self.b.build_right_shift(r_v, i128_ty.const_int(127, false), false, "").map_err(llvm_err)?;
        let carried = self.b.build_int_compare(IntPredicate::NE, carry, i128_ty.const_zero(), "").map_err(llvm_err)?;
        let r_shifted = self.b.build_left_shift(r_v, i128_ty.const_int(1, false), "").map_err(llvm_err)?;
        let r_next = self.b.build_or(r_shifted, bit, "").map_err(llvm_err)?;
        let reaches = self.b.build_int_compare(IntPredicate::UGE, r_next, d, "").map_err(llvm_err)?;
        let ge = self.b.build_or(carried, reaches, "").map_err(llvm_err)?;
        let minus_d = self.b.build_int_sub(r_next, d, "").map_err(llvm_err)?;
        let r_out = self.b.build_select(ge, minus_d, r_next, "").map_err(llvm_err)?.into_int_value();
        let bit_value = self.b.build_left_shift(i128_ty.const_int(1, false), index, "").map_err(llvm_err)?;
        let added = self.b.build_select(ge, bit_value, i128_ty.const_zero(), "").map_err(llvm_err)?.into_int_value();
        let q_out = self.b.build_or(q_v, added, "").map_err(llvm_err)?;
        let more = self.b.build_int_compare(IntPredicate::NE, bit_index, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, lp, done).map_err(llvm_err)?;
        left.add_incoming(&[(&i32_ty.const_int(128, false), wide), (&bit_index, lp)]);
        q.add_incoming(&[(&i128_ty.const_zero(), wide), (&q_out, lp)]);
        r.add_incoming(&[(&i128_ty.const_zero(), wide), (&r_out, lp)]);

        self.b.position_at_end(done);
        self.b.build_store(rem, r_out).map_err(llvm_err)?;
        self.b.build_return(Some(&q_out)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `int128_to_string(v, out)` for `i128` (`signed`) or `u128`: the decimal digits, written backwards into a
    /// 40-byte buffer (39 digits and a sign), then copied into a fresh `String`.
    fn int128_to_string(
        &mut self,
        h: &Helpers<'ctx>,
        udivrem: FunctionValue<'ctx>,
        signed: bool,
    ) -> GenResult<FunctionValue<'ctx>> {
        let i128_ty = self.cx.i128_type();
        let void = self.cx.void_type();
        let name = if signed { "carrot_rt_i128_to_string" } else { "carrot_rt_u128_to_string" };
        let f = self.function(name, void.fn_type(&[i128_ty.into(), self.ptr_ty.into()], false));
        let buf = self.buffer(40)?;
        let end = self.offset(buf, self.usize_ty.const_int(40, false))?;
        let v = Self::int_param(f, 0);
        let zero = i128_ty.const_zero();
        let (neg, magnitude) = if signed {
            let neg = self.b.build_int_compare(IntPredicate::SLT, v, zero, "").map_err(llvm_err)?;
            let minus_v = self.b.build_int_sub(zero, v, "").map_err(llvm_err)?;
            (neg, self.b.build_select(neg, minus_v, v, "").map_err(llvm_err)?.into_int_value())
        } else {
            (self.cx.bool_type().const_zero(), v)
        };
        let rem_slot = self.b.build_alloca(i128_ty, "rem").map_err(llvm_err)?;
        let entry = self.b.get_insert_block().expect("positioned");
        let lp = self.block(f, "digit");
        let sign_store = self.block(f, "sign");
        let finish = self.block(f, "finish");
        let copy = self.block(f, "copy");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;

        self.b.position_at_end(lp);
        let cur = self.b.build_phi(i128_ty, "cur").map_err(llvm_err)?;
        let at = self.b.build_phi(self.ptr_ty, "at").map_err(llvm_err)?;
        let cur_v = cur.as_basic_value().into_int_value();
        let quotient = self
            .call(udivrem, &[cur_v.into(), i128_ty.const_int(10, false).into(), rem_slot.into()])?
            .expect("divrem returns a quotient")
            .into_int_value();
        let digit = self.b.build_load(i128_ty, rem_slot, "").map_err(llvm_err)?.into_int_value();
        let digit = self.b.build_int_truncate(digit, self.i8(), "").map_err(llvm_err)?;
        let ch = self.b.build_int_add(digit, self.i8().const_int(u64::from(b'0'), false), "").map_err(llvm_err)?;
        let slot = self.offset(at.as_basic_value().into_pointer_value(), self.usize_ty.const_all_ones())?;
        self.b.build_store(slot, ch).map_err(llvm_err)?;
        let more = self.b.build_int_compare(IntPredicate::NE, quotient, zero, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, lp, finish).map_err(llvm_err)?;
        cur.add_incoming(&[(&magnitude, entry), (&quotient, lp)]);
        at.add_incoming(&[(&end, entry), (&slot, lp)]);

        // `slot` is the most significant digit. There is room for the sign before it: 39 digits at most.
        self.b.position_at_end(finish);
        let sign_at = self.offset(slot, self.usize_ty.const_all_ones())?;
        self.b.build_conditional_branch(neg, sign_store, copy).map_err(llvm_err)?;
        self.b.position_at_end(sign_store);
        self.b.build_store(sign_at, self.i8().const_int(u64::from(b'-'), false)).map_err(llvm_err)?;
        self.b.build_unconditional_branch(copy).map_err(llvm_err)?;

        self.b.position_at_end(copy);
        let start = self.b.build_phi(self.ptr_ty, "start").map_err(llvm_err)?;
        start.add_incoming(&[(&slot, finish), (&sign_at, sign_store)]);
        let start_v = start.as_basic_value().into_pointer_value();
        let len = self.distance(start_v, end)?;
        self.call(h.alloc_string, &[Self::ptr_param(f, 1).into(), start_v.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `f64_to_string(v: f64, prec: i32, single: bool, out: *String)`. With `prec >= 0` the text is `%.{prec}f`.
    /// Otherwise it is the shortest `%.{p}e` text that `strtod` reads back as the same value (compared as an
    /// `f32` when `single`), which `std`'s formatter turns into positional notation.
    fn f64_to_string(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let f64_ty = self.cx.f64_type();
        let void = self.cx.void_type();
        let f = self.function(
            "carrot_rt_f64_to_string",
            void.fn_type(&[f64_ty.into(), i32_ty.into(), self.cx.bool_type().into(), ptr_ty.into()], false),
        );
        let v = f.get_nth_param(0).expect("a value").into_float_value();
        let (prec, single, out) = (Self::int_param(f, 1), Self::int_param(f, 2), Self::ptr_param(f, 3));
        const CAP: u32 = 640;
        let buf = self.buffer(CAP)?;
        let cap = usize_ty.const_int(u64::from(CAP), false);
        if self.browser {
            let single = self.b.build_int_z_extend(single, i32_ty, "single").map_err(llvm_err)?;
            let host = crate::browserrt::import(
                self.cx,
                self.module,
                "format_float",
                i32_ty.fn_type(&[f64_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into(), usize_ty.into()], false),
            );
            let n = self
                .call(host, &[v.into(), prec.into(), single.into(), buf.into(), cap.into()])?
                .expect("formatter returns a byte count")
                .into_int_value();
            let valid = self.b.build_int_compare(IntPredicate::ULE, n, cap, "valid").map_err(llvm_err)?;
            let n = self.b.build_select(valid, n, i32_ty.const_zero(), "len").map_err(llvm_err)?;
            self.call(h.alloc_string, &[out.into(), buf.into(), n.into()])?;
            self.b.build_return(None).map_err(llvm_err)?;
            return Ok(f);
        }
        let snprintf =
            libc(self.module, "snprintf", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], true));
        let strtod = libc(self.module, "strtod", f64_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let fixed_fmt = self.bytes(b"%.*f ");
        let sci_fmt = self.bytes(b"%.*e ");
        let fixed = self.block(f, "fixed");
        let shortest = self.block(f, "shortest");
        let search = self.block(f, "search");
        let again = self.block(f, "again");
        let done = self.block(f, "done");
        let is_fixed = self.b.build_int_compare(IntPredicate::SGE, prec, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is_fixed, fixed, shortest).map_err(llvm_err)?;

        self.b.position_at_end(fixed);
        let n_fixed = self
            .call(snprintf, &[buf.into(), cap.into(), fixed_fmt.into(), prec.into(), v.into()])?
            .expect("snprintf returns a length")
            .into_int_value();
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(shortest);
        self.b.build_unconditional_branch(search).map_err(llvm_err)?;

        self.b.position_at_end(search);
        let p = self.b.build_phi(i32_ty, "p").map_err(llvm_err)?;
        let p_v = p.as_basic_value().into_int_value();
        let n_sci = self
            .call(snprintf, &[buf.into(), cap.into(), sci_fmt.into(), p_v.into(), v.into()])?
            .expect("snprintf returns a length")
            .into_int_value();
        let parsed = self
            .call(strtod, &[buf.into(), ptr_ty.const_null().into()])?
            .expect("strtod returns a double")
            .into_float_value();
        let same_f64 = self.b.build_float_compare(inkwell::FloatPredicate::OEQ, parsed, v, "").map_err(llvm_err)?;
        let f32_ty = self.cx.f32_type();
        let v32 = self.b.build_float_trunc(v, f32_ty, "").map_err(llvm_err)?;
        let parsed32 = self.b.build_float_trunc(parsed, f32_ty, "").map_err(llvm_err)?;
        let same_f32 = self.b.build_float_compare(inkwell::FloatPredicate::OEQ, parsed32, v32, "").map_err(llvm_err)?;
        let same = self.b.build_select(single, same_f32, same_f64, "").map_err(llvm_err)?.into_int_value();
        let last =
            self.b.build_int_compare(IntPredicate::SGE, p_v, i32_ty.const_int(17, false), "").map_err(llvm_err)?;
        let stop = self.b.build_or(same, last, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(stop, done, again).map_err(llvm_err)?;

        self.b.position_at_end(again);
        let next = self.b.build_int_add(p_v, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_unconditional_branch(search).map_err(llvm_err)?;
        p.add_incoming(&[(&i32_ty.const_zero(), shortest), (&next, again)]);

        self.b.position_at_end(done);
        let n = self.b.build_phi(i32_ty, "n").map_err(llvm_err)?;
        n.add_incoming(&[(&n_fixed, fixed), (&n_sci, search)]);
        let len = self.b.build_int_z_extend(n.as_basic_value().into_int_value(), usize_ty, "").map_err(llvm_err)?;
        self.call(h.alloc_string, &[out.into(), buf.into(), len.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `char_to_string(c: i32, out: *String)`: the UTF-8 encoding of a Unicode scalar value.
    fn char_to_string(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_char_to_string", void.fn_type(&[i32_ty.into(), self.ptr_ty.into()], false));
        let buf = self.buffer(4)?;
        let c = Self::int_param(f, 0);
        let len = self.utf8_encode(f, c, buf)?;
        let args = [Self::ptr_param(f, 1).into(), buf.into(), len.into()];
        self.call(h.alloc_string, &args)?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// Writes the UTF-8 encoding of `c` into `buf` (four bytes) and returns its length (1 to 4).
    fn utf8_encode(
        &mut self,
        f: FunctionValue<'ctx>,
        c: IntValue<'ctx>,
        buf: PointerValue<'ctx>,
    ) -> GenResult<IntValue<'ctx>> {
        let (i8_ty, i32_ty, usize_ty) = (self.i8(), self.i32(), self.usize_ty);
        let join = self.block(f, "utf8.join");
        // (encoded length, smallest code point that needs the next length, leading-byte marker)
        let cases: [(u32, u64, u64); 4] = [(1, 0x80, 0x00), (2, 0x800, 0xC0), (3, 0x10000, 0xE0), (4, 0, 0xF0)];
        let mut incoming = Vec::new();
        for (n, limit, lead) in cases {
            let encode = self.block(f, &format!("utf8.{n}"));
            if n < 4 {
                let next = self.block(f, "test");
                let fits = self
                    .b
                    .build_int_compare(IntPredicate::ULT, c, i32_ty.const_int(limit, false), "")
                    .map_err(llvm_err)?;
                self.b.build_conditional_branch(fits, encode, next).map_err(llvm_err)?;
                self.b.position_at_end(next);
            } else {
                self.b.build_unconditional_branch(encode).map_err(llvm_err)?;
            }
            let test = self.b.get_insert_block().expect("positioned");
            self.b.position_at_end(encode);
            for i in 0..n {
                let shift = 6 * (n - 1 - i);
                let mut bits = self
                    .b
                    .build_right_shift(c, i32_ty.const_int(u64::from(shift), false), false, "")
                    .map_err(llvm_err)?;
                let marker = if i == 0 {
                    lead
                } else {
                    bits = self.b.build_and(bits, i32_ty.const_int(0x3F, false), "").map_err(llvm_err)?;
                    0x80
                };
                let bits = self.b.build_or(bits, i32_ty.const_int(marker, false), "").map_err(llvm_err)?;
                let byte = self.b.build_int_truncate(bits, i8_ty, "").map_err(llvm_err)?;
                let at = self.offset(buf, usize_ty.const_int(u64::from(i), false))?;
                self.b.build_store(at, byte).map_err(llvm_err)?;
            }
            self.b.build_unconditional_branch(join).map_err(llvm_err)?;
            incoming.push((usize_ty.const_int(u64::from(n), false), encode));
            self.b.position_at_end(test);
        }
        self.b.position_at_end(join);
        let len = self.b.build_phi(usize_ty, "len").map_err(llvm_err)?;
        for (v, bb) in &incoming {
            len.add_incoming(&[(v, *bb)]);
        }
        Ok(len.as_basic_value().into_int_value())
    }

    /// `str_starts_with(ptr, len: usize, prefix, prefix_len: usize) -> i1`
    fn str_starts_with(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let memcmp =
            libc(self.module, "memcmp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let bool_ty = self.cx.bool_type();
        let f = self.function(
            "carrot_rt_str_starts_with",
            bool_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let (ptr, len, prefix, prefix_len) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let check = self.block(f, "check");
        let no = self.block(f, "no");
        let done = self.block(f, "done");
        let fits = self.b.build_int_compare(IntPredicate::ULE, prefix_len, len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(fits, check, no).map_err(llvm_err)?;

        self.b.position_at_end(check);
        let r = self.call(memcmp, &[ptr.into(), prefix.into(), prefix_len.into()])?.expect("memcmp returns int");
        let eq = self
            .b
            .build_int_compare(IntPredicate::EQ, r.into_int_value(), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        let check_end = self.b.get_insert_block().expect("positioned");
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(no);
        let no_end = self.b.get_insert_block().expect("positioned");
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        let phi = self.b.build_phi(bool_ty, "starts_with").map_err(llvm_err)?;
        phi.add_incoming(&[(&eq, check_end), (&bool_ty.const_zero(), no_end)]);
        self.b.build_return(Some(&phi.as_basic_value())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_find_char(ptr, len: usize, c: i32) -> i64`: the byte index of the first `c`, or -1. The char is
    /// encoded and searched for, so the result is a byte offset that slicing can use.
    fn str_find_char(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let memcmp =
            libc(self.module, "memcmp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let f = self.function(
            "carrot_rt_str_find_char",
            i64_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), i32_ty.into()], false),
        );
        let (ptr, len, c) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::int_param(f, 2));
        let enc = self.buffer(4)?;
        let n = self.utf8_encode(f, c, enc)?;
        let start = self.b.get_insert_block().expect("positioned");

        let search = self.block(f, "search");
        let test = self.block(f, "test");
        let after = self.block(f, "next");
        let found = self.block(f, "found");
        let missing = self.block(f, "missing");
        self.b.build_unconditional_branch(search).map_err(llvm_err)?;

        self.b.position_at_end(search);
        let i = self.b.build_phi(usize_ty, "i").map_err(llvm_err)?;
        let i_v = i.as_basic_value().into_int_value();
        let end = self.b.build_int_add(i_v, n, "").map_err(llvm_err)?;
        let enough = self.b.build_int_compare(IntPredicate::ULE, end, len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(enough, test, missing).map_err(llvm_err)?;

        self.b.position_at_end(test);
        let at = self.offset(ptr, i_v)?;
        let r = self.call(memcmp, &[at.into(), enc.into(), n.into()])?.expect("memcmp returns int");
        let eq = self
            .b
            .build_int_compare(IntPredicate::EQ, r.into_int_value(), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        let next = self.b.build_int_add(i_v, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(eq, found, after).map_err(llvm_err)?;

        self.b.position_at_end(after);
        self.b.build_unconditional_branch(search).map_err(llvm_err)?;
        i.add_incoming(&[(&usize_ty.const_zero(), start), (&next, after)]);

        self.b.position_at_end(found);
        let at = self.b.build_int_z_extend(i_v, i64_ty, "").map_err(llvm_err)?;
        self.b.build_return(Some(&at)).map_err(llvm_err)?;

        self.b.position_at_end(missing);
        self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    // ----- collections and the prelude -------------------------------------------------

    /// `string_push_char(s: *String, c: i32)`: appends one UTF-8 code point.
    fn string_push_char(&mut self, push_str: FunctionValue<'ctx>, name: &str) -> GenResult<FunctionValue<'ctx>> {
        let ty = self.cx.void_type().fn_type(&[self.ptr_ty.into(), self.i32().into()], false);
        let f = self.function(name, ty);
        let enc = self.buffer(4)?;
        let n = self.utf8_encode(f, Self::int_param(f, 1), enc)?;
        self.call(push_str, &[Self::ptr_param(f, 0).into(), enc.into(), n.into()])?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_eq(ptr, len, ptr2, len2) -> i1`.
    fn str_eq(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, bool_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.cx.bool_type());
        let memcmp =
            libc(self.module, "memcmp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_str_eq", bool_ty.fn_type(&params, false));
        let (a, alen, b, blen) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let same_len = self.b.build_int_compare(IntPredicate::EQ, alen, blen, "").map_err(llvm_err)?;
        let check = self.block(f, "check");
        let no = self.block(f, "no");
        let yes = self.block(f, "yes");
        self.b.build_conditional_branch(same_len, check, no).map_err(llvm_err)?;
        self.b.position_at_end(check);
        let r = self.call(memcmp, &[a.into(), b.into(), alen.into()])?.expect("memcmp returns int").into_int_value();
        let eq = self.b.build_int_compare(IntPredicate::EQ, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(eq, yes, no).map_err(llvm_err)?;
        self.b.position_at_end(yes);
        self.b.build_return(Some(&bool_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(no);
        self.b.build_return(Some(&bool_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_cmp(ptr, len, ptr2, len2) -> i32`: byte order, then length order.
    fn str_cmp(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let memcmp =
            libc(self.module, "memcmp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_str_cmp", i32_ty.fn_type(&params, false));
        let (a, alen, b, blen) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let min = self
            .b
            .build_select(
                self.b.build_int_compare(IntPredicate::ULT, alen, blen, "").map_err(llvm_err)?,
                alen,
                blen,
                "",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let r = self.call(memcmp, &[a.into(), b.into(), min.into()])?.expect("memcmp returns int").into_int_value();
        let differ = self.b.build_int_compare(IntPredicate::NE, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let bytes = self.block(f, "bytes");
        let lengths = self.block(f, "lengths");
        self.b.build_conditional_branch(differ, bytes, lengths).map_err(llvm_err)?;
        self.b.position_at_end(bytes);
        let neg = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let sign =
            self.b.build_select(neg, i32_ty.const_all_ones(), i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_return(Some(&sign)).map_err(llvm_err)?;
        self.b.position_at_end(lengths);
        let lt = self.b.build_int_compare(IntPredicate::ULT, alen, blen, "").map_err(llvm_err)?;
        let eq = self.b.build_int_compare(IntPredicate::EQ, alen, blen, "").map_err(llvm_err)?;
        let less = self
            .b
            .build_select(lt, i32_ty.const_all_ones(), i32_ty.const_int(1, false), "")
            .map_err(llvm_err)?
            .into_int_value();
        let order = self.b.build_select(eq, i32_ty.const_zero(), less, "").map_err(llvm_err)?;
        self.b.build_return(Some(&order)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_hash(acc: i64, ptr, len: usize) -> i64`: FNV-1a over `len` bytes, continuing from `acc`.
    ///
    /// A map needs to hash its keys, and `String` keys hash by their bytes. Starting from the caller's accumulator
    /// lets a `String` field fold into a struct's hash in field order.
    fn str_hash(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i64());
        let params = [i64_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_str_hash", i64_ty.fn_type(&params, false));
        let (start, ptr, len) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let cond = self.block(f, "cond");
        let body = self.block(f, "body");
        let done = self.block(f, "done");
        self.b.build_unconditional_branch(cond).map_err(llvm_err)?;

        self.b.position_at_end(cond);
        let i = self.b.build_phi(usize_ty, "i").map_err(llvm_err)?;
        let acc = self.b.build_phi(i64_ty, "acc").map_err(llvm_err)?;
        let i_v = i.as_basic_value().into_int_value();
        let acc_v = acc.as_basic_value().into_int_value();
        let go = self.b.build_int_compare(IntPredicate::ULT, i_v, len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(go, body, done).map_err(llvm_err)?;

        self.b.position_at_end(body);
        let at = self.offset(ptr, i_v)?;
        let byte = self.b.build_load(self.i8(), at, "").map_err(llvm_err)?.into_int_value();
        let word = self.b.build_int_z_extend(byte, i64_ty, "").map_err(llvm_err)?;
        let mixed = self.b.build_xor(acc_v, word, "").map_err(llvm_err)?;
        let prime = i64_ty.const_int(0x0000_0100_0000_01b3, false);
        let next_acc = self.b.build_int_mul(mixed, prime, "").map_err(llvm_err)?;
        let next_i = self.b.build_int_add(i_v, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_unconditional_branch(cond).map_err(llvm_err)?;
        let entry = f.get_first_basic_block().expect("a function has an entry block");
        i.add_incoming(&[(&usize_ty.const_zero(), entry), (&next_i, body)]);
        acc.add_incoming(&[(&start, entry), (&next_acc, body)]);

        self.b.position_at_end(done);
        self.b.build_return(Some(&acc_v)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `str_find_str(ptr, len, needle, needle_len) -> i64`: the first byte index of `needle`, or -1.
    fn str_find_str(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let memcmp =
            libc(self.module, "memcmp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_str_find_str", i64_ty.fn_type(&params, false));
        let (ptr, len, needle, nlen) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let empty = self.b.build_int_compare(IntPredicate::EQ, nlen, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let search = self.block(f, "search");
        let test = self.block(f, "test");
        let after = self.block(f, "next");
        let found = self.block(f, "found");
        let empty_bb = self.block(f, "empty");
        let missing = self.block(f, "missing");
        let start = self.b.get_insert_block().expect("positioned");
        self.b.build_conditional_branch(empty, empty_bb, search).map_err(llvm_err)?;
        self.b.position_at_end(empty_bb);
        self.b.build_return(Some(&i64_ty.const_zero())).map_err(llvm_err)?;

        self.b.position_at_end(search);
        let i = self.b.build_phi(usize_ty, "i").map_err(llvm_err)?;
        let i_v = i.as_basic_value().into_int_value();
        let end = self.b.build_int_add(i_v, nlen, "").map_err(llvm_err)?;
        let enough = self.b.build_int_compare(IntPredicate::ULE, end, len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(enough, test, missing).map_err(llvm_err)?;
        self.b.position_at_end(test);
        let at = self.offset(ptr, i_v)?;
        let r = self.call(memcmp, &[at.into(), needle.into(), nlen.into()])?.expect("memcmp returns int");
        let same = self
            .b
            .build_int_compare(IntPredicate::EQ, r.into_int_value(), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        let next = self.b.build_int_add(i_v, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(same, found, after).map_err(llvm_err)?;
        self.b.position_at_end(after);
        self.b.build_unconditional_branch(search).map_err(llvm_err)?;
        i.add_incoming(&[(&usize_ty.const_zero(), start), (&next, after)]);
        self.b.position_at_end(found);
        let at = self.b.build_int_z_extend(i_v, i64_ty, "").map_err(llvm_err)?;
        self.b.build_return(Some(&at)).map_err(llvm_err)?;
        self.b.position_at_end(missing);
        self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `parse(ptr, len, out: *i64) -> i1`: a decimal integer with no sign (unsigned) or an optional `-`.
    fn parse_int(&mut self, _h: &Helpers<'ctx>, signed: bool) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i8_ty, i64_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i8(), self.i64(), self.i32());
        let name = if signed { "carrot_rt_parse_i64" } else { "carrot_rt_parse_u64" };
        let f =
            self.function(name, self.cx.bool_type().fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false));
        let (src, len, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let empty = self.b.build_int_compare(IntPredicate::EQ, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let fail = self.block(f, "parse.fail");
        let sign = self.block(f, "parse.sign");
        let digits = self.block(f, "parse.digits");
        self.b.build_conditional_branch(empty, fail, sign).map_err(llvm_err)?;
        self.b.position_at_end(sign);
        let first = self.b.build_load(i8_ty, src, "first").map_err(llvm_err)?.into_int_value();
        let minus = self
            .b
            .build_int_compare(IntPredicate::EQ, first, i8_ty.const_int(u64::from(b'-'), false), "")
            .map_err(llvm_err)?;
        let neg =
            self.b.build_and(minus, self.cx.bool_type().const_int(u64::from(signed), false), "").map_err(llvm_err)?;
        let start = self
            .b
            .build_select(neg, usize_ty.const_int(1, false), usize_ty.const_zero(), "")
            .map_err(llvm_err)?
            .into_int_value();
        let only_sign = self.b.build_int_compare(IntPredicate::UGE, start, len, "").map_err(llvm_err)?;
        let after_sign = self.block(f, "parse.after.sign");
        self.b.build_conditional_branch(only_sign, fail, after_sign).map_err(llvm_err)?;
        self.b.position_at_end(after_sign);
        self.b.build_unconditional_branch(digits).map_err(llvm_err)?;

        self.b.position_at_end(digits);
        let i = self.b.build_phi(usize_ty, "i").map_err(llvm_err)?;
        let acc = self.b.build_phi(i64_ty, "acc").map_err(llvm_err)?;
        let i_v = i.as_basic_value().into_int_value();
        let acc_v = acc.as_basic_value().into_int_value();
        let more = self.b.build_int_compare(IntPredicate::ULT, i_v, len, "").map_err(llvm_err)?;
        let body = self.block(f, "parse.body");
        let done = self.block(f, "parse.done");
        self.b.build_conditional_branch(more, body, done).map_err(llvm_err)?;

        self.b.position_at_end(body);
        let at = self.offset(src, i_v)?;
        let ch = self.b.build_load(i8_ty, at, "").map_err(llvm_err)?.into_int_value();
        let digit = self.b.build_int_sub(ch, i8_ty.const_int(u64::from(b'0'), false), "").map_err(llvm_err)?;
        let digit = self.b.build_int_z_extend(digit, i64_ty, "").map_err(llvm_err)?;
        let bad =
            self.b.build_int_compare(IntPredicate::UGT, digit, i64_ty.const_int(9, false), "").map_err(llvm_err)?;
        let digit_bb = self.block(f, "parse.digit");
        self.b.build_conditional_branch(bad, fail, digit_bb).map_err(llvm_err)?;
        self.b.position_at_end(digit_bb);
        // The largest value that still fits: u64::MAX, i64::MAX, or 2^63 for a negative signed value.
        let limit = if !signed {
            i64_ty.const_all_ones()
        } else {
            self.b
                .build_select(neg, i64_ty.const_int(1 << 63, false), i64_ty.const_int(i64::MAX as u64, false), "")
                .map_err(llvm_err)?
                .into_int_value()
        };
        let space = self.b.build_int_sub(limit, digit, "").map_err(llvm_err)?;
        let allowed = self.b.build_int_unsigned_div(space, i64_ty.const_int(10, false), "").map_err(llvm_err)?;
        let too_big = self.b.build_int_compare(IntPredicate::UGT, acc_v, allowed, "").map_err(llvm_err)?;
        let next_bb = self.block(f, "parse.next");
        self.b.build_conditional_branch(too_big, fail, next_bb).map_err(llvm_err)?;
        self.b.position_at_end(next_bb);
        let ten = self.b.build_int_mul(acc_v, i64_ty.const_int(10, false), "").map_err(llvm_err)?;
        let next_acc = self.b.build_int_add(ten, digit, "").map_err(llvm_err)?;
        let next_i = self.b.build_int_add(i_v, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_unconditional_branch(digits).map_err(llvm_err)?;
        i.add_incoming(&[(&start, after_sign), (&next_i, next_bb)]);
        acc.add_incoming(&[(&i64_ty.const_zero(), after_sign), (&next_acc, next_bb)]);

        self.b.position_at_end(done);
        let value: BasicValueEnum<'ctx> = if signed {
            let negated = self.b.build_int_sub(i64_ty.const_zero(), acc_v, "").map_err(llvm_err)?;
            self.b.build_select(neg, negated, acc_v, "").map_err(llvm_err)?
        } else {
            acc_v.into()
        };
        self.b.build_store(out, value).map_err(llvm_err)?;
        self.b.build_return(Some(&self.cx.bool_type().const_int(1, false))).map_err(llvm_err)?;

        self.b.position_at_end(fail);
        self.b.build_return(Some(&self.cx.bool_type().const_zero())).map_err(llvm_err)?;
        let _ = i32_ty;
        Ok(f)
    }

    /// `read_to_string(path, path_len, out: *String) -> i32`: the file's bytes; 0, or the OS error code.
    fn read_to_string(
        &mut self,
        _h: &Helpers<'ctx>,
        alloc_string: FunctionValue<'ctx>,
        push_str: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let fread = libc(
            self.module,
            "fread",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let ferror = libc(self.module, "ferror", i32_ty.fn_type(&[ptr_ty.into()], false));
        let fclose = libc(self.module, "fclose", i32_ty.fn_type(&[ptr_ty.into()], false));
        let f = self.function(
            "carrot_rt_read_to_string",
            i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let (path, plen, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let cpath = self.fs_path(path, plen, malloc, None, None)?;
        let file = self.open_stream(cpath, "rb")?;
        let null = self.b.build_is_null(file, "").map_err(llvm_err)?;
        let ok = self.block(f, "read.open");
        let fail = self.block(f, "read.fail");
        self.b.build_conditional_branch(null, fail, ok).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(ok);
        let buf = self.buffer(4096)?;
        let chunk = self.block(f, "read.chunk");
        let done = self.block(f, "read.done");
        self.b.build_unconditional_branch(chunk).map_err(llvm_err)?;
        self.b.position_at_end(chunk);
        let n = self
            .call(
                fread,
                &[buf.into(), usize_ty.const_int(1, false).into(), usize_ty.const_int(4096, false).into(), file.into()],
            )?
            .expect("fread returns a size")
            .into_int_value();
        let empty = self.b.build_int_compare(IntPredicate::EQ, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let append = self.block(f, "read.append");
        self.b.build_conditional_branch(empty, done, append).map_err(llvm_err)?;
        self.b.position_at_end(append);
        self.call(push_str, &[out.into(), buf.into(), n.into()])?;
        self.b.build_unconditional_branch(chunk).map_err(llvm_err)?;

        self.b.position_at_end(done);
        // The loop leaves the `String` in `out`; `alloc_string` is only used to zero it on failure paths.
        let _ = alloc_string;
        // `fread` reports a read error only through the stream's error flag, and the code is `errno`; keep it
        // before `fclose`, which may set its own.
        let bad = self.call(ferror, &[file.into()])?.expect("ferror returns a flag").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::NE, bad, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let code = self.last_error(true)?;
        self.call(fclose, &[file.into()])?;
        self.call(free, &[cpath.into()])?;
        let status = self.b.build_select(failed, code, i32_ty.const_zero(), "read.status").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `write_file(path, path_len, text, text_len) -> i32`: 0, or the OS error code.
    fn write_file(&mut self, _h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let fwrite = libc(
            self.module,
            "fwrite",
            usize_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let fclose = libc(self.module, "fclose", i32_ty.fn_type(&[ptr_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_write_file", i32_ty.fn_type(&params, false));
        let (path, plen, text, tlen) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let cpath = self.fs_path(path, plen, malloc, None, None)?;
        let file = self.open_stream(cpath, "wb")?;
        let null = self.b.build_is_null(file, "").map_err(llvm_err)?;
        let ok = self.block(f, "write.open");
        let fail = self.block(f, "write.fail");
        self.b.build_conditional_branch(null, fail, ok).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(ok);
        let written = self
            .call(fwrite, &[text.into(), usize_ty.const_int(1, false).into(), tlen.into(), file.into()])?
            .expect("fwrite returns a size")
            .into_int_value();
        let short = self.b.build_int_compare(IntPredicate::NE, written, tlen, "").map_err(llvm_err)?;
        // `fwrite` and `fclose` both report a failure through `errno`; keep the write's own code when it was
        // the write that failed, and the close's otherwise.
        let write_code = self.last_error(true)?;
        let closed = self.call(fclose, &[file.into()])?.expect("fclose returns an int").into_int_value();
        let close_code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        let close_failed =
            self.b.build_int_compare(IntPredicate::NE, closed, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let failed = self.b.build_or(short, close_failed, "write.failed").map_err(llvm_err)?;
        let code = self.b.build_select(short, write_code, close_code, "write.code").map_err(llvm_err)?.into_int_value();
        let status = self.b.build_select(failed, code, i32_ty.const_zero(), "write.status").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_open(path, path_len, read, write, append, truncate, create, create_new) -> i32`: `open`/`_wopen` with
    /// the flags the options name, returning the descriptor or -1. `create_new` implies `create`. The standard
    /// library rejects the option combinations the system would reject inconsistently (`spec/stdlib.md`, "Files and
    /// file handles").
    fn file_open(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [
            ptr_ty.into(),
            usize_ty.into(),
            i32_ty.into(),
            i32_ty.into(),
            i32_ty.into(),
            i32_ty.into(),
            i32_ty.into(),
            i32_ty.into(),
        ];
        let f = self.function("carrot_rt_file_open", i32_ty.fn_type(&params, false));
        let (path, plen) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let options: Vec<IntValue<'ctx>> = (2..8).map(|i| Self::int_param(f, i)).collect();
        let c = if self.wasi {
            // wasi-libc uses POSIX open modes layered over WASI Preview 1 fd flags.
            // Values are asserted by the SDK-backed runtime test.
            OpenFlagConstants {
                read_only: 0x0400_0000,
                write_only: 0x1000_0000,
                read_write: 0x1400_0000,
                append: 0x1,
                truncate: 0x8000,
                create: 0x1000,
                exclusive: 0x4000,
                binary: 0,
            }
        } else {
            open_flag_constants(self.windows, self.darwin)
        };
        let zero = i32_ty.const_zero();
        let flag = |v: u32| i32_ty.const_int(u64::from(v), false);
        let nonzero = |v: IntValue<'ctx>| -> GenResult<IntValue<'ctx>> {
            self.b.build_int_compare(IntPredicate::NE, v, zero, "").map_err(llvm_err)
        };
        let read = nonzero(options[0])?;
        let write = nonzero(options[1])?;
        let append = nonzero(options[2])?;
        let truncate = nonzero(options[3])?;
        let create = nonzero(options[4])?;
        let create_new = nonzero(options[5])?;
        let writes = self.b.build_or(write, append, "writes").map_err(llvm_err)?;
        // `append` opens for writing too, and `read` with either is the read-write mode.
        let both = self.b.build_and(read, writes, "both").map_err(llvm_err)?;
        let plain = self
            .b
            .build_select(writes, flag(c.write_only), flag(c.read_only), "access")
            .map_err(llvm_err)?
            .into_int_value();
        let mut flags =
            self.b.build_select(both, flag(c.read_write), plain, "flags").map_err(llvm_err)?.into_int_value();
        let append_flag = self.b.build_select(append, flag(c.append), zero, "").map_err(llvm_err)?.into_int_value();
        flags = self.b.build_or(flags, append_flag, "").map_err(llvm_err)?;
        let truncate_flag =
            self.b.build_select(truncate, flag(c.truncate), zero, "").map_err(llvm_err)?.into_int_value();
        flags = self.b.build_or(flags, truncate_flag, "").map_err(llvm_err)?;
        // `create_new` is `create` plus `exclusive`; whichever is set, the file is made when it is missing.
        let exclusive = flag(c.create | c.exclusive);
        let created_plain = self.b.build_select(create, flag(c.create), zero, "").map_err(llvm_err)?.into_int_value();
        let created = self.b.build_select(create_new, exclusive, created_plain, "").map_err(llvm_err)?.into_int_value();
        flags = self.b.build_or(flags, created, "").map_err(llvm_err)?;
        let private = if self.windows {
            c.binary | 0x0080 // _O_NOINHERIT
        } else if self.wasi {
            0 // No inherited descriptors on this target (wasi-libc's O_CLOEXEC is zero).
        } else if self.darwin {
            0x1000000 // O_CLOEXEC
        } else {
            0x80000 // O_CLOEXEC
        };
        flags = self.b.build_or(flags, flag(private), "").map_err(llvm_err)?;
        let cpath = self.fs_path(path, plen, malloc, Some(file_error), None)?;
        let mode = i32_ty.const_int(open_create_mode(self.windows), false);
        // `open` and `_wopen` are variadic: the mode is an unnamed argument. The declaration must say so, because
        // Darwin's arm64 ABI passes unnamed arguments on the stack; a fixed three-argument declaration would lose
        // the mode there and create the file with whatever the stack held.
        let open_ty = i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], true);
        let fd = if self.windows {
            let open = libc(self.module, "_wopen", open_ty);
            self.call(open, &[cpath.into(), flags.into(), mode.into()])?
        } else {
            let open = libc(self.module, "open", open_ty);
            self.call(open, &[cpath.into(), flags.into(), mode.into()])?
        };
        let fd = fd.expect("open returns an int").into_int_value();
        // The descriptor is -1 on failure; keep `errno` before `free`, which may set its own.
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        let failed =
            self.b.build_int_compare(IntPredicate::SLT, fd, i32_ty.const_zero(), "failed").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&fd)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_read(fd, out: *List<u8>, max) -> isize`: appends up to `max` bytes read from `fd` to the list at
    /// `out`, growing its buffer, and returns how many. Zero is the end of the file and -1 a read error. The list's
    /// length changes only when bytes were read.
    fn file_read(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let params = [i32_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_file_read", usize_ty.fn_type(&params, false));
        let (fd, out, max) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let ptr_field = self.b.build_struct_gep(self.string_ty, out, 0, "list.ptr").map_err(llvm_err)?;
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "list.len").map_err(llvm_err)?;
        let cap_field = self.b.build_struct_gep(self.string_ty, out, 2, "list.cap").map_err(llvm_err)?;
        let zero = usize_ty.const_zero();
        let empty = self.b.build_int_compare(IntPredicate::EQ, max, zero, "empty").map_err(llvm_err)?;
        let check = self.block(f, "read.check");
        let none = self.block(f, "read.none");
        self.b.build_conditional_branch(empty, none, check).map_err(llvm_err)?;
        self.b.position_at_end(none);
        self.b.build_return(Some(&zero)).map_err(llvm_err)?;

        self.b.position_at_end(check);
        let len = self.b.build_load(usize_ty, len_field, "len").map_err(llvm_err)?.into_int_value();
        let cap = self.b.build_load(usize_ty, cap_field, "cap").map_err(llvm_err)?.into_int_value();
        let needed = self.b.build_int_add(len, max, "needed").map_err(llvm_err)?;
        let full = self.b.build_int_compare(IntPredicate::ULT, cap, needed, "full").map_err(llvm_err)?;
        let grow = self.block(f, "read.grow");
        let read = self.block(f, "read.read");
        self.b.build_conditional_branch(full, grow, read).map_err(llvm_err)?;

        // Grow the buffer like a `List` does: double it, at least to what the read needs, and at least four bytes.
        self.b.position_at_end(grow);
        let doubled = self.b.build_int_mul(cap, usize_ty.const_int(2, false), "doubled").map_err(llvm_err)?;
        let wide = self
            .b
            .build_select(
                self.b.build_int_compare(IntPredicate::ULT, doubled, needed, "").map_err(llvm_err)?,
                needed,
                doubled,
                "cap",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let grown = self
            .b
            .build_select(
                self.b
                    .build_int_compare(IntPredicate::ULT, wide, usize_ty.const_int(4, false), "")
                    .map_err(llvm_err)?,
                usize_ty.const_int(4, false),
                wide,
                "cap",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let data = self.b.build_load(ptr_ty, ptr_field, "ptr").map_err(llvm_err)?.into_pointer_value();
        let fresh = self.call_rt_realloc(data, grown)?;
        self.b.build_store(ptr_field, fresh).map_err(llvm_err)?;
        self.b.build_store(cap_field, grown).map_err(llvm_err)?;
        self.b.build_unconditional_branch(read).map_err(llvm_err)?;

        self.b.position_at_end(read);
        let len = self.b.build_load(usize_ty, len_field, "len").map_err(llvm_err)?.into_int_value();
        let data = self.b.build_load(ptr_ty, ptr_field, "ptr").map_err(llvm_err)?.into_pointer_value();
        let dest = self.offset(data, len)?;
        let read = platform::read(self.cx, self.module, usize_ty, self.windows)?;
        let n = self.call(read, &[fd.into(), dest.into(), max.into()])?.expect("read returns a size").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, n, zero, "failed").map_err(llvm_err)?;
        let failed_block = self.block(f, "read.failed");
        let done = self.block(f, "read.done");
        self.b.build_conditional_branch(failed, failed_block, done).map_err(llvm_err)?;
        self.b.position_at_end(failed_block);
        let code = self.last_error(true)?;
        self.b.build_store(file_error, code).map_err(llvm_err)?;
        self.b.build_return(Some(&usize_ty.const_all_ones())).map_err(llvm_err)?;

        self.b.position_at_end(done);
        let next = self.b.build_int_add(len, n, "next").map_err(llvm_err)?;
        self.b.build_store(len_field, next).map_err(llvm_err)?;
        self.b.build_return(Some(&n)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_write(fd, data, len: usize) -> isize`: writes a prefix of `data` and returns how many bytes the system
    /// took, or -1. A short write is not an error; `Write.write_all` calls again for the rest.
    fn file_write(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let params = [i32_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_file_write", usize_ty.fn_type(&params, false));
        let (fd, data, len) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let zero = usize_ty.const_zero();
        let write = platform::write(self.cx, self.module, usize_ty, self.windows)?;
        let n =
            self.call(write, &[fd.into(), data.into(), len.into()])?.expect("write returns a size").into_int_value();
        let code = self.last_error(true)?;
        let failed = self.b.build_int_compare(IntPredicate::SLT, n, zero, "failed").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&n)).map_err(llvm_err)?;
        Ok(f)
    }

    /// Size of an open regular file, or -1 when no useful size is available.
    fn file_size(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, i64_ty, ptr_ty) = (self.i32(), self.i64(), self.ptr_ty);
        let f = self.function("carrot_rt_file_size", i64_ty.fn_type(&[i32_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let symbol = if self.windows {
            "_fstat64"
        } else if self.darwin && !self.aarch64 {
            "fstat$INODE64"
        } else {
            "fstat"
        };
        let stat = libc(self.module, symbol, i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false));
        let buf = self.b.build_alloca(i64_ty.array_type(self.sys.stat_words), "stat.buf").map_err(llvm_err)?;
        let status = self.call(stat, &[fd.into(), buf.into()])?.expect("fstat returns status").into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let fill = self.block(f, "size.fill");
        let fail = self.block(f, "size.fail");
        self.b.build_conditional_branch(ok, fill, fail).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let mode_ptr = self.offset(buf, self.usize_ty.const_int(self.sys.stat_mode_offset, false))?;
        let mode_ty = if self.sys.stat_mode_bytes == 2 { self.cx.i16_type() } else { i32_ty };
        let mode = self.b.build_load(mode_ty, mode_ptr, "mode").map_err(llvm_err)?.into_int_value();
        let kind = self.b.build_and(mode, mode_ty.const_int(S_IFMT, false), "").map_err(llvm_err)?;
        let regular = self
            .b
            .build_int_compare(IntPredicate::EQ, kind, mode_ty.const_int(S_IFREG, false), "")
            .map_err(llvm_err)?;
        let size_ptr = self.offset(buf, self.usize_ty.const_int(self.sys.stat_size_offset, false))?;
        let size = self.b.build_load(i64_ty, size_ptr, "size").map_err(llvm_err)?.into_int_value();
        let result =
            self.b.build_select(regular, size, i64_ty.const_all_ones(), "").map_err(llvm_err)?.into_int_value();
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_seek(fd, offset: i64, whence: i32) -> i64`: the new position, or -1.
    fn file_seek(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let params = [i32_ty.into(), i64_ty.into(), i32_ty.into()];
        let f = self.function("carrot_rt_file_seek", i64_ty.fn_type(&params, false));
        let (fd, offset, whence) = (Self::int_param(f, 0), Self::int_param(f, 1), Self::int_param(f, 2));
        let seek = platform::lseek(self.cx, self.module, self.windows)?;
        let position = self.call(seek, &[fd.into(), offset.into(), whence.into()])?;
        let position = position.expect("lseek returns a position").into_int_value();
        let code = self.last_error(true)?;
        let minus_one = i64_ty.const_all_ones();
        let failed = self.b.build_int_compare(IntPredicate::EQ, position, minus_one, "failed").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&position)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_sync(fd) -> i32`: `fsync` / `_commit`; 0 on success.
    fn file_sync(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let f = self.function("carrot_rt_file_sync", i32_ty.fn_type(&[i32_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let fsync = platform::fsync(self.cx, self.module, self.windows)?;
        let sync = self.call(fsync, &[fd.into()])?;
        let status = sync.expect("sync returns an int").into_int_value();
        let code = self.last_error(true)?;
        let failed = self.b.build_int_compare(IntPredicate::NE, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_set_len(fd, size: u64) -> i32`: `ftruncate` / `_chsize_s`; 0 on success.
    fn file_set_len(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let params = [i32_ty.into(), i64_ty.into()];
        let f = self.function("carrot_rt_file_set_len", i32_ty.fn_type(&params, false));
        let (fd, size) = (Self::int_param(f, 0), Self::int_param(f, 1));
        let truncate = platform::ftruncate(self.cx, self.module, self.windows)?;
        let status = self.call(truncate, &[fd.into(), size.into()])?;
        let status = status.expect("the resize returns an int").into_int_value();
        let code = self.last_error(true)?;
        let failed = self.b.build_int_compare(IntPredicate::NE, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_close(fd) -> i32`: `close` / `_close`; 0 on success.
    fn file_close(&mut self, file_error: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let f = self.function("carrot_rt_file_close", i32_ty.fn_type(&[i32_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let close_fn = platform::close(self.cx, self.module, self.windows)?;
        let close = self.call(close_fn, &[fd.into()])?;
        let status = close.expect("close returns an int").into_int_value();
        let code = self.last_error(true)?;
        let failed = self.b.build_int_compare(IntPredicate::NE, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let stored = self.b.build_select(failed, code, i32_ty.const_zero(), "file.code").map_err(llvm_err)?;
        self.b.build_store(file_error, stored).map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `file_error() -> i32`: the OS code of the last failed file operation.
    fn file_error(&mut self, global: PointerValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let f = self.function("carrot_rt_file_error", i32_ty.fn_type(&[], false));
        let code = self.b.build_load(i32_ty, global, "file.error").map_err(llvm_err)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `read_dir(path, path_len, out: *List<String>) -> i32`: the entry names; 0, or the OS error code. `.`
    /// and `..` are skipped. On failure `out` may hold a valid prefix which the caller drops.
    fn read_dir(&mut self, h: &Helpers<'ctx>, bytes: bool) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into()];
        let symbol = if bytes { "carrot_rt_read_dir_bytes" } else { "carrot_rt_read_dir" };
        let f = self.function(symbol, i32_ty.fn_type(&params, false));
        let (path, plen, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        for (i, name) in ["list.ptr", "list.len", "list.cap"].iter().enumerate() {
            let field = self.b.build_struct_gep(self.string_ty, out, i as u32, name).map_err(llvm_err)?;
            if i == 0 {
                self.b.build_store(field, ptr_ty.const_null()).map_err(llvm_err)?;
            } else {
                self.b.build_store(field, usize_ty.const_zero()).map_err(llvm_err)?;
            }
        }
        let cpath = self.cstring_of(path, plen, malloc)?;
        if self.windows {
            self.read_dir_windows(f, cpath, free, out, (!bytes).then_some(h))?;
        } else {
            self.read_dir_unix(f, cpath, free, out, (!bytes).then_some(h))?;
        }
        Ok(f)
    }

    /// The POSIX half of `read_dir`: `opendir`/`readdir`/`closedir` and `d_name` at the host's offset.
    fn read_dir_unix(
        &mut self,
        f: FunctionValue<'ctx>,
        path: PointerValue<'ctx>,
        free: FunctionValue<'ctx>,
        out: PointerValue<'ctx>,
        text: Option<&Helpers<'ctx>>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let opendir = libc(self.module, "opendir", ptr_ty.fn_type(&[ptr_ty.into()], false));
        let readdir = libc(self.module, "readdir", ptr_ty.fn_type(&[ptr_ty.into()], false));
        let closedir = libc(self.module, "closedir", i32_ty.fn_type(&[ptr_ty.into()], false));
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let dir = self.call(opendir, &[path.into()])?.expect("opendir returns a pointer").into_pointer_value();
        let missing = self.b.build_is_null(dir, "").map_err(llvm_err)?;
        let open = self.block(f, "read_dir.open");
        let fail = self.block(f, "read_dir.fail");
        self.b.build_conditional_branch(missing, fail, open).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.last_error(true)?;
        self.call(free, &[path.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(open);
        let scan = self.block(f, "read_dir.scan");
        let entry = self.block(f, "read_dir.entry");
        let append = self.block(f, "read_dir.append");
        let scan_end = self.block(f, "read_dir.scan_end");
        let read_fail = self.block(f, "read_dir.read_fail");
        let done = self.block(f, "read_dir.done");
        self.b.build_unconditional_branch(scan).map_err(llvm_err)?;

        self.b.position_at_end(scan);
        // `readdir` returns NULL both at the end of the listing and on an error, and only sets `errno` for the
        // error; zero it first so the two can be told apart.
        let errno = self.errno_ptr()?;
        self.b.build_store(errno, i32_ty.const_zero()).map_err(llvm_err)?;
        let ent = self.call(readdir, &[dir.into()])?.expect("readdir returns a pointer").into_pointer_value();
        let end = self.b.build_is_null(ent, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(end, scan_end, entry).map_err(llvm_err)?;

        self.b.position_at_end(scan_end);
        let code = self.b.build_load(i32_ty, errno, "readdir.errno").map_err(llvm_err)?.into_int_value();
        let bad = self.b.build_int_compare(IntPredicate::NE, code, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(bad, read_fail, done).map_err(llvm_err)?;

        self.b.position_at_end(read_fail);
        self.call(closedir, &[dir.into()])?;
        self.call(free, &[path.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(entry);
        let name = self.offset(ent, usize_ty.const_int(self.sys.dirent_name_offset, false))?;
        let nlen = self.call(strlen, &[name.into()])?.expect("strlen returns a size").into_int_value();
        let skip = self.is_dot_or_dotdot(name, nlen)?;
        self.b.build_conditional_branch(skip, scan, append).map_err(llvm_err)?;

        self.b.position_at_end(append);
        if text.is_some() {
            let valid = self.validate_entry_name(f, name, nlen)?;
            self.call(closedir, &[dir.into()])?;
            self.call(free, &[path.into()])?;
            self.b.build_return(Some(&self.eilseq())).map_err(llvm_err)?;
            self.b.position_at_end(valid);
        }
        self.list_append_name(f, out, name, nlen, text)?;
        self.b.build_unconditional_branch(scan).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.call(closedir, &[dir.into()])?;
        self.call(free, &[path.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(())
    }

    /// Validate POSIX bytes before allocating or overwriting a String. The eager caller owns its directory
    /// and temporary path; a lazy iterator is closed by its public handle owner after the error.
    fn validate_entry_name(
        &mut self,
        f: FunctionValue<'ctx>,
        name: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    ) -> GenResult<BasicBlock<'ctx>> {
        let validator = self.module.get_function("carrot.sso.valid_utf8").expect("linked string runtime");
        let valid = self.call(validator, &[name.into(), len.into()])?.expect("boolean result").into_int_value();
        let good = self.block(f, "dir.utf8");
        let bad = self.block(f, "dir.invalid_utf8");
        self.b.build_conditional_branch(valid, good, bad).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        Ok(good)
    }

    /// POSIX EILSEQ (carrot_tir::ioerror maps each target's code to InvalidData).
    fn eilseq(&self) -> IntValue<'ctx> {
        self.i32().const_int(
            if self.wasi {
                25
            } else if self.darwin {
                92
            } else {
                84
            },
            false,
        )
    }

    /// The Windows half of `read_dir`: `FindFirstFileW` over `path\*`, with `WIN32_FIND_DATAW`'s layout.
    fn read_dir_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        path: PointerValue<'ctx>,
        free: FunctionValue<'ctx>,
        out: PointerValue<'ctx>,
        text: Option<&Helpers<'ctx>>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let find_next = libc(self.module, "FindNextFileW", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let find_close = libc(self.module, "FindClose", i32_ty.fn_type(&[ptr_ty.into()], false));
        let data = self.b.build_alloca(self.i64().array_type(FIND_DATA_WORDS), "find.data").map_err(llvm_err)?;
        let name = self.b.build_alloca(self.i8().array_type(FIND_NAME_BYTES), "find.name").map_err(llvm_err)?;
        let (handle, open_code) = self.find_first(f, path, data)?;
        self.call(free, &[path.into()])?;
        let handle_int = self.b.build_ptr_to_int(handle, usize_ty, "find.handle").map_err(llvm_err)?;
        let invalid =
            self.b.build_int_compare(IntPredicate::EQ, handle_int, usize_ty.const_all_ones(), "").map_err(llvm_err)?;
        let open = self.block(f, "read_dir.open");
        let fail = self.block(f, "read_dir.fail");
        self.b.build_conditional_branch(invalid, fail, open).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&open_code)).map_err(llvm_err)?;

        self.b.position_at_end(open);
        let entry = self.block(f, "read_dir.entry");
        let named = self.block(f, "read_dir.named");
        let bad_name = self.block(f, "read_dir.bad_name");
        let append = self.block(f, "read_dir.append");
        let next = self.block(f, "read_dir.next");
        let next_end = self.block(f, "read_dir.next_end");
        let next_fail = self.block(f, "read_dir.next_fail");
        let done = self.block(f, "read_dir.done");
        self.b.build_unconditional_branch(entry).map_err(llvm_err)?;

        self.b.position_at_end(entry);
        let nlen = self.find_name(data, name, named, bad_name)?;
        self.b.position_at_end(bad_name);
        let code = self.last_win32_error()?;
        self.call(find_close, &[handle.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        self.b.position_at_end(named);
        let skip = self.is_dot_or_dotdot(name, nlen)?;
        self.b.build_conditional_branch(skip, next, append).map_err(llvm_err)?;

        self.b.position_at_end(append);
        self.list_append_name(f, out, name, nlen, text)?;
        self.b.build_unconditional_branch(next).map_err(llvm_err)?;

        self.b.position_at_end(next);
        let more = self
            .call(find_next, &[handle.into(), data.into()])?
            .expect("FindNextFileW returns a flag")
            .into_int_value();
        let has_more = self.b.build_int_compare(IntPredicate::NE, more, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(has_more, entry, next_end).map_err(llvm_err)?;

        // `ERROR_NO_MORE_FILES` is the normal end of the listing; any other code is a failure.
        self.b.position_at_end(next_end);
        let code = self.last_error(false)?;
        let last = self
            .b
            .build_int_compare(
                IntPredicate::EQ,
                code,
                i32_ty.const_int(u64::from(ERROR_NO_MORE_FILES), false),
                "no.more",
            )
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(last, done, next_fail).map_err(llvm_err)?;

        self.b.position_at_end(next_fail);
        self.call(find_close, &[handle.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(done);
        self.call(find_close, &[handle.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(())
    }

    /// Starts a Windows listing of the NUL-terminated UTF-8 directory `path`: `FindFirstFileW` over `path\*` into
    /// `data`. Returns the search handle, `INVALID_HANDLE_VALUE` on failure, and the code that explains a failure.
    fn find_first(
        &mut self,
        f: FunctionValue<'ctx>,
        path: PointerValue<'ctx>,
        data: PointerValue<'ctx>,
    ) -> GenResult<(PointerValue<'ctx>, IntValue<'ctx>)> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let find = libc(self.module, "FindFirstFileW", ptr_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let handle_slot = self.b.build_alloca(usize_ty, "find.handle").map_err(llvm_err)?;
        let code_slot = self.b.build_alloca(i32_ty, "find.code").map_err(llvm_err)?;
        self.b.build_store(handle_slot, usize_ty.const_all_ones()).map_err(llvm_err)?;
        let pattern = self.find_pattern(path)?;
        let len = self.call(strlen, &[pattern.into()])?.expect("strlen returns a size").into_int_value();
        let convert = self.module.get_function("carrot_rt_wide_fs_path").expect("Windows path converter exists");
        let wide = self
            .call(convert, &[pattern.into(), len.into(), code_slot.into()])?
            .expect("path conversion returns a pointer")
            .into_pointer_value();
        self.call_rt_free(pattern)?;
        let search = self.block(f, "find.search");
        let done = self.block(f, "find.done");
        let bad_path = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(bad_path, done, search).map_err(llvm_err)?;

        self.b.position_at_end(search);
        let handle = self
            .call(find, &[wide.into(), data.into()])?
            .expect("FindFirstFileW returns a handle")
            .into_pointer_value();
        // The code is read before the free, which may change it.
        let code = self.last_error(false)?;
        self.b.build_store(code_slot, code).map_err(llvm_err)?;
        let handle = self.b.build_ptr_to_int(handle, usize_ty, "").map_err(llvm_err)?;
        self.b.build_store(handle_slot, handle).map_err(llvm_err)?;
        self.call(free, &[wide.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(done);
        let handle = self.b.build_load(usize_ty, handle_slot, "").map_err(llvm_err)?.into_int_value();
        let handle = self.b.build_int_to_ptr(handle, ptr_ty, "find.handle").map_err(llvm_err)?;
        let code = self.b.build_load(i32_ty, code_slot, "find.code").map_err(llvm_err)?.into_int_value();
        Ok((handle, code))
    }

    /// Writes the entry name in the `WIN32_FIND_DATAW` at `data` to `out` (`FIND_NAME_BYTES` long) as UTF-8, and
    /// branches to `named` with the returned byte count, or to `bad_name` when the name has an unpaired surrogate:
    /// it has no UTF-8 form, and a replacement character could name another file.
    fn find_name(
        &mut self,
        data: PointerValue<'ctx>,
        out: PointerValue<'ctx>,
        named: BasicBlock<'ctx>,
        bad_name: BasicBlock<'ctx>,
    ) -> GenResult<IntValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let params = [
            i32_ty.into(),
            i32_ty.into(),
            ptr_ty.into(),
            i32_ty.into(),
            ptr_ty.into(),
            i32_ty.into(),
            ptr_ty.into(),
            ptr_ty.into(),
        ];
        let convert = libc(self.module, "WideCharToMultiByte", i32_ty.fn_type(&params, false));
        let wide = self.offset(data, usize_ty.const_int(FIND_DATA_FILE_NAME_OFFSET, false))?;
        // CP_UTF8 with WC_ERR_INVALID_CHARS; the length -1 converts up to and including the NUL.
        let written = self
            .call(
                convert,
                &[
                    i32_ty.const_int(65001, false).into(),
                    i32_ty.const_int(0x80, false).into(),
                    wide.into(),
                    i32_ty.const_all_ones().into(),
                    out.into(),
                    i32_ty.const_int(u64::from(FIND_NAME_BYTES), false).into(),
                    ptr_ty.const_null().into(),
                    ptr_ty.const_null().into(),
                ],
            )?
            .expect("WideCharToMultiByte returns a count")
            .into_int_value();
        let len = self.b.build_int_sub(written, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let len = self.b.build_int_z_extend(len, usize_ty, "name.len").map_err(llvm_err)?;
        let bad = self.b.build_int_compare(IntPredicate::EQ, written, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(bad, bad_name, named).map_err(llvm_err)?;
        Ok(len)
    }

    /// The UTF-8 form of the `FindFirstFileW` pattern for the NUL-terminated directory `path`: `path` + (`\` unless it already ends
    /// in a separator) + `*` + NUL, in a runtime block the caller frees.
    fn find_pattern(&mut self, path: PointerValue<'ctx>) -> GenResult<PointerValue<'ctx>> {
        let usize_ty = self.usize_ty;
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let len = self.call(strlen, &[path.into()])?.expect("strlen returns a size").into_int_value();
        // `path` + (`\` unless it already ends in a separator) + `*` + NUL. The empty path reads its own
        // NUL byte as the "last" one, which never needs a separator.
        let has_char = self.b.build_int_compare(IntPredicate::UGT, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let last_index = self
            .b
            .build_select(
                has_char,
                self.b.build_int_sub(len, usize_ty.const_int(1, false), "").map_err(llvm_err)?,
                usize_ty.const_zero(),
                "",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let last_at = self.offset(path, last_index)?;
        let last = self.b.build_load(self.i8(), last_at, "path.last").map_err(llvm_err)?.into_int_value();
        let i8_ty = self.i8();
        let slash = self
            .b
            .build_int_compare(IntPredicate::EQ, last, i8_ty.const_int(u64::from(b'/'), false), "")
            .map_err(llvm_err)?;
        let backslash = self
            .b
            .build_int_compare(IntPredicate::EQ, last, i8_ty.const_int(u64::from(b'\\'), false), "")
            .map_err(llvm_err)?;
        let separator = self.b.build_or(slash, backslash, "").map_err(llvm_err)?;
        let needs_sep =
            self.b.build_and(has_char, self.b.build_not(separator, "").map_err(llvm_err)?, "").map_err(llvm_err)?;
        let extra = self
            .b
            .build_select(needs_sep, usize_ty.const_int(1, false), usize_ty.const_zero(), "")
            .map_err(llvm_err)?
            .into_int_value();
        let total = self.b.build_int_add(len, extra, "").map_err(llvm_err)?;
        let total = self.b.build_int_add(total, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let pattern = self.call_rt_alloc(total)?;
        self.b.build_memcpy(pattern, 1, path, 1, len).map_err(|e| format!("LLVM builder error: {e}"))?;
        let sep_at = self.offset(pattern, len)?;
        let sep_byte = self
            .b
            .build_select(needs_sep, i8_ty.const_int(u64::from(b'\\'), false), i8_ty.const_zero(), "")
            .map_err(llvm_err)?;
        self.b.build_store(sep_at, sep_byte).map_err(llvm_err)?;
        let star_at = self.offset(pattern, self.b.build_int_add(len, extra, "").map_err(llvm_err)?)?;
        self.b.build_store(star_at, i8_ty.const_int(u64::from(b'*'), false)).map_err(llvm_err)?;
        let nul_at =
            self.offset(pattern, self.b.build_int_sub(total, usize_ty.const_int(1, false), "").map_err(llvm_err)?)?;
        self.b.build_store(nul_at, i8_ty.const_zero()).map_err(llvm_err)?;
        Ok(pattern)
    }

    /// `dir_open(path, path_len, out: *u64) -> i32`: opens a directory for `dir_next`; 0, or the OS error code
    /// (issue #1021). On Unix the handle is the `DIR *`. On Windows it is a `malloc` block of `[HANDLE, pending:
    /// i64, WIN32_FIND_DATAW]`, where `pending` says the entry `FindFirstFileW` found has not been returned yet.
    fn dir_open(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into()];
        let f = self.function("carrot_rt_dir_open", i32_ty.fn_type(&params, false));
        let (path, plen, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let cpath = self.cstring_of(path, plen, malloc)?;
        let open = self.block(f, "dir_open.open");
        let fail = self.block(f, "dir_open.fail");
        if self.windows {
            let size = 16 + u64::from(FIND_DATA_WORDS) * 8;
            let state = self
                .call(malloc, &[usize_ty.const_int(size, false).into()])?
                .expect("malloc returns a pointer")
                .into_pointer_value();
            let data = self.offset(state, usize_ty.const_int(16, false))?;
            let (handle, code) = self.find_first(f, cpath, data)?;
            self.call(free, &[cpath.into()])?;
            let handle_int = self.b.build_ptr_to_int(handle, usize_ty, "find.handle").map_err(llvm_err)?;
            let invalid = self
                .b
                .build_int_compare(IntPredicate::EQ, handle_int, usize_ty.const_all_ones(), "")
                .map_err(llvm_err)?;
            self.b.build_conditional_branch(invalid, fail, open).map_err(llvm_err)?;
            self.b.position_at_end(fail);
            self.call(free, &[state.into()])?;
            self.b.build_return(Some(&code)).map_err(llvm_err)?;
            self.b.position_at_end(open);
            self.b.build_store(state, handle).map_err(llvm_err)?;
            let pending = self.offset(state, usize_ty.const_int(8, false))?;
            self.b.build_store(pending, i64_ty.const_int(1, false)).map_err(llvm_err)?;
            let id = self.b.build_ptr_to_int(state, i64_ty, "dir.handle").map_err(llvm_err)?;
            self.b.build_store(out, id).map_err(llvm_err)?;
        } else {
            let opendir = libc(self.module, "opendir", ptr_ty.fn_type(&[ptr_ty.into()], false));
            let dir = self.call(opendir, &[cpath.into()])?.expect("opendir returns a pointer").into_pointer_value();
            let missing = self.b.build_is_null(dir, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(missing, fail, open).map_err(llvm_err)?;
            self.b.position_at_end(fail);
            let code = self.last_error(true)?;
            self.call(free, &[cpath.into()])?;
            self.b.build_return(Some(&code)).map_err(llvm_err)?;
            self.b.position_at_end(open);
            self.call(free, &[cpath.into()])?;
            let id = self.b.build_ptr_to_int(dir, i64_ty, "dir.handle").map_err(llvm_err)?;
            self.b.build_store(out, id).map_err(llvm_err)?;
        }
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `dir_next(handle: u64, out: *String, kind: *u64) -> i32`: replaces `out` with the next name in the listing,
    /// skipping `.` and `..`, and stores the entry's kind code in `kind`; 0 for a name, -1 at the end, or the OS
    /// error code. `out`'s buffer is reused and grows only when the name does not fit.
    ///
    /// The kind is what the listing itself reports, with no further system call (issue #1127): `d_type` on Unix,
    /// `dwFileAttributes` on Windows. The codes are `metadata`'s kind flags (1 file, 2 directory, 4 link) plus 8 for
    /// any other kind and 16 when the system did not say (`DT_UNKNOWN`), so `std` asks `metadata` instead.
    fn dir_next(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let params = [i64_ty.into(), ptr_ty.into(), ptr_ty.into()];
        let f = self.function("carrot_rt_dir_next", i32_ty.fn_type(&params, false));
        let (handle, out, kind_out) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::ptr_param(f, 2));
        let end_code = i32_ty.const_all_ones();
        let entry = self.block(f, "dir_next.entry");
        let set = self.block(f, "dir_next.set");
        if self.windows {
            let find_next = libc(self.module, "FindNextFileW", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            let state = self.b.build_int_to_ptr(handle, ptr_ty, "dir.state").map_err(llvm_err)?;
            let pending_at = self.offset(state, usize_ty.const_int(8, false))?;
            let data = self.offset(state, usize_ty.const_int(16, false))?;
            let name = self.b.build_alloca(self.i8().array_type(FIND_NAME_BYTES), "find.name").map_err(llvm_err)?;
            let first = self.block(f, "dir_next.first");
            let advance = self.block(f, "dir_next.advance");
            let no_more = self.block(f, "dir_next.no_more");
            let pending = self.b.build_load(i64_ty, pending_at, "pending").map_err(llvm_err)?.into_int_value();
            let has_first =
                self.b.build_int_compare(IntPredicate::NE, pending, i64_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_conditional_branch(has_first, first, advance).map_err(llvm_err)?;

            self.b.position_at_end(first);
            self.b.build_store(pending_at, i64_ty.const_zero()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(entry).map_err(llvm_err)?;

            self.b.position_at_end(advance);
            let find = self.b.build_load(ptr_ty, state, "find.handle").map_err(llvm_err)?;
            let more = self
                .call(find_next, &[find.into(), data.into()])?
                .expect("FindNextFileW returns a flag")
                .into_int_value();
            let has_more =
                self.b.build_int_compare(IntPredicate::NE, more, i32_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_conditional_branch(has_more, entry, no_more).map_err(llvm_err)?;

            // `ERROR_NO_MORE_FILES` is the normal end of the listing; any other code is a failure.
            self.b.position_at_end(no_more);
            let code = self.last_error(false)?;
            let no_more_files = i32_ty.const_int(u64::from(ERROR_NO_MORE_FILES), false);
            let last = self.b.build_int_compare(IntPredicate::EQ, code, no_more_files, "").map_err(llvm_err)?;
            let status = self.b.build_select(last, end_code, code, "dir.status").map_err(llvm_err)?;
            self.b.build_return(Some(&status)).map_err(llvm_err)?;

            self.b.position_at_end(entry);
            let named = self.block(f, "dir_next.named");
            let bad_name = self.block(f, "dir_next.bad_name");
            let nlen = self.find_name(data, name, named, bad_name)?;
            self.b.position_at_end(bad_name);
            let code = self.last_win32_error()?;
            self.b.build_return(Some(&code)).map_err(llvm_err)?;
            self.b.position_at_end(named);
            let skip = self.is_dot_or_dotdot(name, nlen)?;
            self.b.build_conditional_branch(skip, advance, set).map_err(llvm_err)?;
            self.b.position_at_end(set);
            // Any reparse point is a link, as `metadata` reports it; otherwise the directory bit decides.
            let attrs = self.b.build_load(i32_ty, data, "find.attrs").map_err(llvm_err)?.into_int_value();
            let reparse =
                self.b.build_and(attrs, i32_ty.const_int(FILE_ATTRIBUTE_REPARSE_POINT, false), "").map_err(llvm_err)?;
            let is_link =
                self.b.build_int_compare(IntPredicate::NE, reparse, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let dir_bit =
                self.b.build_and(attrs, i32_ty.const_int(FILE_ATTRIBUTE_DIRECTORY, false), "").map_err(llvm_err)?;
            let is_dir =
                self.b.build_int_compare(IntPredicate::NE, dir_bit, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let plain = self
                .b
                .build_select(is_dir, i64_ty.const_int(KIND_DIR, false), i64_ty.const_int(KIND_FILE, false), "")
                .map_err(llvm_err)?;
            let code = self
                .b
                .build_select(is_link, i64_ty.const_int(KIND_LINK, false).into(), plain, "dir.kind")
                .map_err(llvm_err)?;
            self.b.build_store(kind_out, code).map_err(llvm_err)?;
            self.string_set(out, name, nlen)?;
        } else {
            let readdir = libc(self.module, "readdir", ptr_ty.fn_type(&[ptr_ty.into()], false));
            let dir = self.b.build_int_to_ptr(handle, ptr_ty, "dir").map_err(llvm_err)?;
            let scan = self.block(f, "dir_next.scan");
            let scan_end = self.block(f, "dir_next.scan_end");
            self.b.build_unconditional_branch(scan).map_err(llvm_err)?;

            // `readdir` returns NULL both at the end of the listing and on an error, and only sets `errno` for the
            // error; zero it first so the two can be told apart.
            self.b.position_at_end(scan);
            let errno = self.errno_ptr()?;
            self.b.build_store(errno, i32_ty.const_zero()).map_err(llvm_err)?;
            let ent = self.call(readdir, &[dir.into()])?.expect("readdir returns a pointer").into_pointer_value();
            let end = self.b.build_is_null(ent, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(end, scan_end, entry).map_err(llvm_err)?;

            self.b.position_at_end(scan_end);
            let code = self.b.build_load(i32_ty, errno, "readdir.errno").map_err(llvm_err)?.into_int_value();
            let bad = self.b.build_int_compare(IntPredicate::NE, code, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let status = self.b.build_select(bad, code, end_code, "dir.status").map_err(llvm_err)?;
            self.b.build_return(Some(&status)).map_err(llvm_err)?;

            self.b.position_at_end(entry);
            let name = self.offset(ent, usize_ty.const_int(self.sys.dirent_name_offset, false))?;
            let nlen = self.call(strlen, &[name.into()])?.expect("strlen returns a size").into_int_value();
            let skip = self.is_dot_or_dotdot(name, nlen)?;
            self.b.build_conditional_branch(skip, scan, set).map_err(llvm_err)?;
            self.b.position_at_end(set);
            let valid = self.validate_entry_name(f, name, nlen)?;
            self.b.build_return(Some(&self.eilseq())).map_err(llvm_err)?;
            self.b.position_at_end(valid);
            let type_at = self.offset(ent, usize_ty.const_int(self.sys.dirent_type_offset, false))?;
            let d_type = self.b.build_load(self.i8(), type_at, "d_type").map_err(llvm_err)?.into_int_value();
            let mut code = i64_ty.const_int(KIND_OTHER, false);
            // wasi-libc exposes the Preview 1 filetype discriminants in d_type.
            let (regular, directory, symlink) = if self.wasi { (4, 3, 7) } else { (DT_REG, DT_DIR, DT_LNK) };
            for (dt, kind) in
                [(DT_UNKNOWN, KIND_UNKNOWN), (regular, KIND_FILE), (directory, KIND_DIR), (symlink, KIND_LINK)]
            {
                let hit = self
                    .b
                    .build_int_compare(IntPredicate::EQ, d_type, self.i8().const_int(dt, false), "")
                    .map_err(llvm_err)?;
                code = self
                    .b
                    .build_select(hit, i64_ty.const_int(kind, false), code, "dir.kind")
                    .map_err(llvm_err)?
                    .into_int_value();
            }
            self.b.build_store(kind_out, code).map_err(llvm_err)?;
            self.string_set(out, name, nlen)?;
        }
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `dir_close(handle: u64)`: `closedir`, or `FindClose` and the state block's `free`.
    fn dir_close(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, i32_ty, i64_ty) = (self.ptr_ty, self.i32(), self.i64());
        let f = self.function("carrot_rt_dir_close", self.cx.void_type().fn_type(&[i64_ty.into()], false));
        let handle = Self::int_param(f, 0);
        let at = self.b.build_int_to_ptr(handle, ptr_ty, "dir").map_err(llvm_err)?;
        if self.windows {
            let find_close = libc(self.module, "FindClose", i32_ty.fn_type(&[ptr_ty.into()], false));
            let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
            let find = self.b.build_load(ptr_ty, at, "find.handle").map_err(llvm_err)?;
            self.call(find_close, &[find.into()])?;
            self.call(free, &[at.into()])?;
        } else {
            let closedir = libc(self.module, "closedir", i32_ty.fn_type(&[ptr_ty.into()], false));
            self.call(closedir, &[at.into()])?;
        }
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// Reuse a caller-owned String (including an inline owner) for a directory entry's name.
    /// The OS owns the source bytes independently of the output. Keeping the old capacity lets
    /// subsequent long path components reuse the same heap allocation.
    fn string_set(&mut self, out: PointerValue<'ctx>, name: PointerValue<'ctx>, nlen: IntValue<'ctx>) -> GenResult<()> {
        let cap = self
            .call(self.module.get_function("carrot.sso.cap").expect("String ABI"), &[out.into()])?
            .expect("capacity");
        self.call(
            self.module.get_function("carrot.sso.setlen").expect("String ABI"),
            &[out.into(), self.usize_ty.const_zero().into(), cap.into()],
        )?;
        self.call(
            self.module.get_function("carrot_rt_string_value_push").expect("String append"),
            &[out.into(), name.into(), nlen.into()],
        )?;
        Ok(())
    }

    /// Whether the NUL-terminated `name` of `nlen` bytes is `.` or `..`.
    fn is_dot_or_dotdot(&mut self, name: PointerValue<'ctx>, nlen: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let (usize_ty, i8_ty) = (self.usize_ty, self.i8());
        let dot = i8_ty.const_int(u64::from(b'.'), false);
        let first = self.b.build_load(i8_ty, name, "name.first").map_err(llvm_err)?.into_int_value();
        let first_dot = self.b.build_int_compare(IntPredicate::EQ, first, dot, "").map_err(llvm_err)?;
        let one =
            self.b.build_int_compare(IntPredicate::EQ, nlen, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let two =
            self.b.build_int_compare(IntPredicate::EQ, nlen, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let second_at = self.offset(name, usize_ty.const_int(1, false))?;
        let second = self.b.build_load(i8_ty, second_at, "name.second").map_err(llvm_err)?.into_int_value();
        let second_dot = self.b.build_int_compare(IntPredicate::EQ, second, dot, "").map_err(llvm_err)?;
        let parent = self.b.build_and(two, second_dot, "").map_err(llvm_err)?;
        let dot_or_parent = self.b.build_or(one, parent, "").map_err(llvm_err)?;
        self.b.build_and(first_dot, dot_or_parent, "name.skip").map_err(llvm_err)
    }

    /// Appends the NUL-terminated `name` of `nlen` bytes to the `{ptr, len, cap}` list at `out`, growing the
    /// buffer when it is full. The builder is left in the block after the append.
    fn list_append_name(
        &mut self,
        f: FunctionValue<'ctx>,
        out: PointerValue<'ctx>,
        name: PointerValue<'ctx>,
        nlen: IntValue<'ctx>,
        text: Option<&Helpers<'ctx>>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let elem_size = 3 * u64::from(self.usize_ty.get_bit_width() / 8);
        let ptr_field = self.b.build_struct_gep(self.string_ty, out, 0, "list.ptr").map_err(llvm_err)?;
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "list.len").map_err(llvm_err)?;
        let cap_field = self.b.build_struct_gep(self.string_ty, out, 2, "list.cap").map_err(llvm_err)?;
        let len = self.b.build_load(usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let cap = self.b.build_load(usize_ty, cap_field, "").map_err(llvm_err)?.into_int_value();
        let full = self.b.build_int_compare(IntPredicate::EQ, len, cap, "").map_err(llvm_err)?;
        let grow = self.block(f, "list.grow");
        let append = self.block(f, "list.append");
        self.b.build_conditional_branch(full, grow, append).map_err(llvm_err)?;

        self.b.position_at_end(grow);
        let empty = self.b.build_int_compare(IntPredicate::EQ, cap, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let twice = self.b.build_int_mul(cap, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let grown = self
            .b
            .build_select(empty, usize_ty.const_int(8, false), twice, "list.cap")
            .map_err(llvm_err)?
            .into_int_value();
        let old = self.b.build_load(ptr_ty, ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let bytes = self.b.build_int_mul(grown, usize_ty.const_int(elem_size, false), "").map_err(llvm_err)?;
        let fresh = self.call_rt_realloc(old, bytes)?;
        self.b.build_store(ptr_field, fresh).map_err(llvm_err)?;
        self.b.build_store(cap_field, grown).map_err(llvm_err)?;
        self.b.build_unconditional_branch(append).map_err(llvm_err)?;

        self.b.position_at_end(append);
        let len = self.b.build_load(usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let ptr = self.b.build_load(ptr_ty, ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, ptr, &[len], "list.elem") }.map_err(llvm_err)?;
        if let Some(h) = text {
            self.call(h.alloc_string, &[elem.into(), name.into(), nlen.into()])?;
        } else {
            self.copy_to_byte_list(elem, name, nlen)?;
        }
        let next = self.b.build_int_add(len, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(len_field, next).map_err(llvm_err)?;
        Ok(())
    }

    /// `create_dir(path, path_len) -> i32`: `mkdir`/`_wmkdir`; 0, or the OS error code.
    fn create_dir(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let f = self.function("carrot_rt_create_dir", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let (path, plen) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let cpath = self.fs_path(path, plen, malloc, None, None)?;
        let status = if self.windows {
            let mkdir = libc(self.module, "_wmkdir", i32_ty.fn_type(&[ptr_ty.into()], false));
            self.call(mkdir, &[cpath.into()])?
        } else {
            let mkdir = libc(self.module, "mkdir", i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], false));
            self.call(mkdir, &[cpath.into(), i32_ty.const_int(0o777, false).into()])?
        };
        let status = status.expect("mkdir returns an int").into_int_value();
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let result = self.b.build_select(ok, i32_ty.const_zero(), code, "mkdir.status").map_err(llvm_err)?;
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `remove_dir(path, path_len) -> i32`: `rmdir`/`_wrmdir`.
    fn remove_dir(&mut self) -> GenResult<FunctionValue<'ctx>> {
        self.remove_path("carrot_rt_remove_dir", "rmdir", "_wrmdir")
    }

    /// `remove_file(path, path_len) -> i32`: `unlink`/`_wunlink` (a symbolic link is removed, not its target).
    fn remove_file(&mut self) -> GenResult<FunctionValue<'ctx>> {
        self.remove_path("carrot_rt_remove_file", "unlink", "_wunlink")
    }

    /// A one-path removal: `(path, path_len) -> i32`; 0, or the OS error code.
    fn remove_path(&mut self, name: &str, unix: &str, windows: &str) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let f = self.function(name, i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let (path, plen) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let cpath = self.fs_path(path, plen, malloc, None, None)?;
        let symbol = if self.windows { windows } else { unix };
        let remove = libc(self.module, symbol, i32_ty.fn_type(&[ptr_ty.into()], false));
        let status = self.call(remove, &[cpath.into()])?.expect("the removal returns an int").into_int_value();
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let result = self.b.build_select(ok, i32_ty.const_zero(), code, "remove.status").map_err(llvm_err)?;
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `rename(from, from_len, to, to_len) -> i32`: `rename`, or `MoveFileExW` with
    /// `MOVEFILE_REPLACE_EXISTING` on Windows; 0, or the OS error code. Do not allow a cross-volume copy.
    fn rename(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()];
        let f = self.function("carrot_rt_rename", i32_ty.fn_type(&params, false));
        let (from, flen) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let (to, tlen) = (Self::ptr_param(f, 2), Self::int_param(f, 3));
        let cfrom = self.fs_path(from, flen, malloc, None, None)?;
        let cto = self.fs_path(to, tlen, malloc, None, Some(cfrom))?;
        if self.windows {
            let move_file =
                libc(self.module, "MoveFileExW", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), i32_ty.into()], false));
            let ok = self
                .call(
                    move_file,
                    &[cfrom.into(), cto.into(), i32_ty.const_int(MOVEFILE_REPLACE_EXISTING, false).into()],
                )?
                .expect("MoveFileExW returns a flag")
                .into_int_value();
            let code = self.last_win32_error()?;
            self.call(free, &[cfrom.into()])?;
            self.call(free, &[cto.into()])?;
            let moved = self.b.build_int_compare(IntPredicate::NE, ok, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let status = self.b.build_select(moved, i32_ty.const_zero(), code, "rename.status").map_err(llvm_err)?;
            self.b.build_return(Some(&status)).map_err(llvm_err)?;
        } else {
            let rename = libc(self.module, "rename", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            let status =
                self.call(rename, &[cfrom.into(), cto.into()])?.expect("rename returns an int").into_int_value();
            let code = self.last_error(true)?;
            self.call(free, &[cfrom.into()])?;
            self.call(free, &[cto.into()])?;
            let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let status = self.b.build_select(ok, i32_ty.const_zero(), code, "rename.status").map_err(llvm_err)?;
            self.b.build_return(Some(&status)).map_err(llvm_err)?;
        }
        Ok(f)
    }

    /// `metadata(path, path_len, out: *RawMetadata) -> i32`: five 8-byte words, `{ size, mode, modified,
    /// accessed, flags }`. The entry itself is read (`lstat` on Unix), so a symbolic link reports its own kind.
    fn metadata(&mut self, descriptor: bool) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let symbol = match (descriptor, self.windows, self.darwin && !self.aarch64) {
            (true, true, _) => "_fstat64",
            (false, true, _) => "_wstat64",
            (true, false, true) => "fstat$INODE64",
            (false, false, true) => "lstat$INODE64",
            (true, false, false) => "fstat",
            (false, false, false) => "lstat",
        };
        let source_type = if descriptor { i32_ty.into() } else { ptr_ty.into() };
        let stat = libc(self.module, symbol, i32_ty.fn_type(&[source_type, ptr_ty.into()], false));
        let (f, input, cpath, out) = if descriptor {
            let f = self.function("carrot_rt_file_metadata", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false));
            (f, Self::int_param(f, 0).into(), None, Self::ptr_param(f, 1))
        } else {
            let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into()];
            let f = self.function("carrot_rt_metadata", i32_ty.fn_type(&params, false));
            let (path, plen, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
            let cpath = self.fs_path(path, plen, malloc, None, None)?;
            (f, cpath.into(), Some(cpath), out)
        };
        let buf = self.b.build_alloca(i64_ty.array_type(self.sys.stat_words), "stat.buf").map_err(llvm_err)?;
        let status = self.call(stat, &[input, buf.into()])?.expect("stat returns an int").into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let fill = self.block(f, "meta.fill");
        let fail = self.block(f, "meta.fail");
        self.b.build_conditional_branch(ok, fill, fail).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.last_error(true)?;
        let missing_code = self
            .b
            .build_int_compare(IntPredicate::EQ, code, i32_ty.const_zero(), "stat.code.missing")
            .map_err(llvm_err)?;
        let code = self.b.build_select(missing_code, i32_ty.const_all_ones(), code, "stat.code").map_err(llvm_err)?;
        if let Some(cpath) = cpath {
            self.call(free, &[cpath.into()])?;
        }
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(fill);
        let load = |b: &Builder<'ctx>, offset: u64, ty: IntType<'ctx>, name: &str| -> GenResult<IntValue<'ctx>> {
            let at = self.offset(buf, usize_ty.const_int(offset, false))?;
            Ok(b.build_load(ty, at, name).map_err(llvm_err)?.into_int_value())
        };
        let size = load(&self.b, self.sys.stat_size_offset, i64_ty, "stat.size")?;
        let mode_ty = if self.sys.stat_mode_bytes == 2 { self.cx.i16_type() } else { self.cx.i32_type() };
        let mode_raw = load(&self.b, self.sys.stat_mode_offset, mode_ty, "stat.mode")?;
        let mode = self.b.build_int_z_extend(mode_raw, i64_ty, "stat.mode.wide").map_err(llvm_err)?;
        let modified = load(&self.b, self.sys.stat_mtime_offset, i64_ty, "stat.mtime")?;
        let accessed = load(&self.b, self.sys.stat_atime_offset, i64_ty, "stat.atime")?;
        let kind = self.b.build_and(mode, i64_ty.const_int(S_IFMT, false), "stat.kind").map_err(llvm_err)?;
        let is_file =
            self.b.build_int_compare(IntPredicate::EQ, kind, i64_ty.const_int(S_IFREG, false), "").map_err(llvm_err)?;
        let is_dir =
            self.b.build_int_compare(IntPredicate::EQ, kind, i64_ty.const_int(S_IFDIR, false), "").map_err(llvm_err)?;
        let is_symlink = if let Some(cpath) = cpath.filter(|_| self.windows) {
            // `_wstat64` follows a link, so when a path was given read the entry's attributes too. A descriptor
            // already names its open object; inspecting the original path may give a different file's attributes.
            let attributes = libc(self.module, "GetFileAttributesW", i32_ty.fn_type(&[ptr_ty.into()], false));
            let attrs =
                self.call(attributes, &[cpath.into()])?.expect("GetFileAttributesW returns an int").into_int_value();
            let invalid = self
                .b
                .build_int_compare(IntPredicate::EQ, attrs, i32_ty.const_int(INVALID_FILE_ATTRIBUTES, false), "")
                .map_err(llvm_err)?;
            let reparse =
                self.b.build_and(attrs, i32_ty.const_int(FILE_ATTRIBUTE_REPARSE_POINT, false), "").map_err(llvm_err)?;
            let is_link =
                self.b.build_int_compare(IntPredicate::NE, reparse, i32_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_and(self.b.build_not(invalid, "").map_err(llvm_err)?, is_link, "").map_err(llvm_err)?
        } else {
            self.b.build_int_compare(IntPredicate::EQ, kind, i64_ty.const_int(S_IFLNK, false), "").map_err(llvm_err)?
        };
        let no = self.cx.bool_type().const_zero();
        let file_flag = self.b.build_select(is_symlink, no, is_file, "").map_err(llvm_err)?.into_int_value();
        let dir_flag = self.b.build_select(is_symlink, no, is_dir, "").map_err(llvm_err)?.into_int_value();
        let file_flag = self.b.build_int_z_extend(file_flag, i64_ty, "").map_err(llvm_err)?;
        let dir_flag = self.b.build_int_z_extend(dir_flag, i64_ty, "").map_err(llvm_err)?;
        let link_flag = self.b.build_int_z_extend(is_symlink, i64_ty, "").map_err(llvm_err)?;
        let dir_flag = self.b.build_left_shift(dir_flag, i64_ty.const_int(1, false), "").map_err(llvm_err)?;
        let link_flag = self.b.build_left_shift(link_flag, i64_ty.const_int(2, false), "").map_err(llvm_err)?;
        let flags = self.b.build_or(file_flag, dir_flag, "").map_err(llvm_err)?;
        let flags = self.b.build_or(flags, link_flag, "").map_err(llvm_err)?;
        for (offset, value) in [(0, size), (8, mode), (16, modified), (24, accessed), (32, flags)] {
            let at = self.offset(out, usize_ty.const_int(offset, false))?;
            self.b.build_store(at, value).map_err(llvm_err)?;
        }
        if let Some(cpath) = cpath {
            self.call(free, &[cpath.into()])?;
        }
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `canonicalize(path, path_len, out: *String) -> i32`: the absolute, normalized path with every symbolic
    /// link resolved, or the system's error code. The path must exist. On Unix it is `realpath`; on Windows the
    /// path is opened (`CreateFileW`, which follows links and junctions) and the open file's final path is read
    /// (`GetFinalPathNameByHandleW`). That path keeps its `\\?\` prefix; `std.fs.canonicalize` removes it.
    fn canonicalize(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into()];
        let f = self.function("carrot_rt_canonicalize", i32_ty.fn_type(&params, false));
        let (path, plen, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        // Every failure leaves an empty, valid `String` behind.
        self.call(h.alloc_string, &[out.into(), ptr_ty.const_null().into(), usize_ty.const_zero().into()])?;
        if self.windows {
            self.canonicalize_windows(f, h, path, plen, out)?;
            return Ok(f);
        }
        let cpath = self.cstring_of(path, plen, malloc)?;
        let realpath = libc(self.module, "realpath", ptr_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let resolved = self
            .call(realpath, &[cpath.into(), ptr_ty.const_null().into()])?
            .expect("realpath returns a pointer")
            .into_pointer_value();
        let missing = self.b.build_is_null(resolved, "").map_err(llvm_err)?;
        let ok = self.block(f, "canon.ok");
        let fail = self.block(f, "canon.fail");
        self.b.build_conditional_branch(missing, fail, ok).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.last_error(true)?;
        self.call(free, &[cpath.into()])?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        self.b.position_at_end(ok);
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let len = self.call(strlen, &[resolved.into()])?.expect("strlen returns a size").into_int_value();
        self.call(h.alloc_string, &[out.into(), resolved.into(), len.into()])?;
        self.call(free, &[resolved.into()])?;
        self.call(free, &[cpath.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(f)
    }

    /// The Windows body of `canonicalize`: open the path without access rights, following links, and ask for the
    /// open file's final path. `FILE_FLAG_BACKUP_SEMANTICS` lets a directory be opened. Each failure returns the
    /// Win32 code of the call that failed.
    fn canonicalize_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        h: &Helpers<'ctx>,
        path: PointerValue<'ctx>,
        plen: IntValue<'ctx>,
        out: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let create_file = libc(
            self.module,
            "CreateFileW",
            i64_ty.fn_type(
                &[
                    ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    i64_ty.into(),
                ],
                false,
            ),
        );
        let final_path = libc(
            self.module,
            "GetFinalPathNameByHandleW",
            i32_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i32_ty.into(), i32_ty.into()], false),
        );
        let close_handle = libc(self.module, "CloseHandle", i32_ty.fn_type(&[i64_ty.into()], false));

        let bytes = self.b.build_alloca(usize_ty, "canon.bytes").map_err(llvm_err)?;
        let wide = self.fs_path(path, plen, malloc, None, None)?;
        let handle = self
            .call(
                create_file,
                &[
                    wide.into(),
                    i32_ty.const_zero().into(),
                    i32_ty.const_int(FILE_SHARE_ALL, false).into(),
                    ptr_ty.const_null().into(),
                    i32_ty.const_int(OPEN_EXISTING, false).into(),
                    i32_ty.const_int(FILE_FLAG_BACKUP_SEMANTICS, false).into(),
                    i64_ty.const_zero().into(),
                ],
            )?
            .expect("CreateFileW returns a handle")
            .into_int_value();
        // Read the code before `free` can disturb it.
        let open_code = self.last_error(false)?;
        self.call(free, &[wide.into()])?;
        let unopened =
            self.b.build_int_compare(IntPredicate::EQ, handle, i64_ty.const_all_ones(), "").map_err(llvm_err)?;
        let opened = self.block(f, "canon.opened");
        let open_fail = self.block(f, "canon.openfail");
        self.b.build_conditional_branch(unopened, open_fail, opened).map_err(llvm_err)?;
        self.b.position_at_end(open_fail);
        self.b.build_return(Some(&open_code)).map_err(llvm_err)?;

        self.b.position_at_end(opened);
        let size = usize_ty.const_int(FINAL_PATH_UNITS * 2, false);
        let buf = self.call(malloc, &[size.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let capacity = i32_ty.const_int(FINAL_PATH_UNITS, false);
        // `FILE_NAME_NORMALIZED | VOLUME_NAME_DOS` is 0: a drive-letter path such as `\\?\C:\dir`.
        let written = self
            .call(final_path, &[handle.into(), buf.into(), capacity.into(), i32_ty.const_zero().into()])?
            .expect("GetFinalPathNameByHandleW returns a count")
            .into_int_value();
        let final_code = self.last_error(false)?;
        self.call(close_handle, &[handle.into()])?;
        // Zero is a failure; a count at or above the capacity is the size the path would need.
        let empty = self.b.build_int_compare(IntPredicate::EQ, written, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let too_long = self.b.build_int_compare(IntPredicate::UGE, written, capacity, "").map_err(llvm_err)?;
        let failed = self.b.build_or(empty, too_long, "").map_err(llvm_err)?;
        let convert = self.block(f, "canon.convert");
        let final_fail = self.block(f, "canon.finalfail");
        self.b.build_conditional_branch(failed, final_fail, convert).map_err(llvm_err)?;
        self.b.position_at_end(final_fail);
        self.call(free, &[buf.into()])?;
        self.b.build_return(Some(&final_code)).map_err(llvm_err)?;

        self.b.position_at_end(convert);
        let count = self.b.build_int_z_extend(written, usize_ty, "").map_err(llvm_err)?;
        let text = self.wide_to_utf8(buf, count, bytes)?;
        self.call(free, &[buf.into()])?;
        let unconverted = self.b.build_is_null(text, "").map_err(llvm_err)?;
        let store = self.block(f, "canon.store");
        let convert_fail = self.block(f, "canon.convertfail");
        self.b.build_conditional_branch(unconverted, convert_fail, store).map_err(llvm_err)?;
        self.b.position_at_end(convert_fail);
        self.b.build_return(Some(&i32_ty.const_int(u64::from(ERROR_INVALID_NAME), false))).map_err(llvm_err)?;

        self.b.position_at_end(store);
        let len = self.b.build_load(usize_ty, bytes, "canon.len").map_err(llvm_err)?.into_int_value();
        self.call(h.alloc_string, &[out.into(), text.into(), len.into()])?;
        self.call(free, &[text.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(())
    }

    /// Opens the stream of a path `fs_path` made: `fopen`, or `_wfopen` with a UTF-16 mode on Windows.
    fn open_stream(&mut self, path: PointerValue<'ctx>, mode: &str) -> GenResult<PointerValue<'ctx>> {
        let open = platform::fopen_stream(self.cx, self.module, self.windows)?;
        let mode = if self.windows {
            let unit = self.cx.i16_type();
            let units: Vec<_> = mode.encode_utf16().chain([0]).map(|u| unit.const_int(u64::from(u), false)).collect();
            let value = unit.const_array(&units);
            let global = self.module.add_global(value.get_type(), None, "carrot_rt_wide_mode");
            global.set_initializer(&value);
            global.set_constant(true);
            global.set_linkage(Linkage::Private);
            global.as_pointer_value()
        } else {
            self.bytes(format!("{mode}\0").as_bytes())
        };
        Ok(self.call(open, &[path.into(), mode.into()])?.expect("fopen returns a pointer").into_pointer_value())
    }

    /// Materialize the path for a filesystem call. On Windows, conversion failure returns immediately:
    /// descriptor calls store the reason in their error slot and return -1; others return the OS code.
    /// A two-path operation also frees the first path when conversion of the second fails.
    fn fs_path(
        &mut self,
        path: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        malloc: FunctionValue<'ctx>,
        file_error: Option<PointerValue<'ctx>>,
        earlier: Option<PointerValue<'ctx>>,
    ) -> GenResult<PointerValue<'ctx>> {
        if !self.windows {
            return self.cstring_of(path, len, malloc);
        }
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let f = self.b.get_insert_block().and_then(|b| b.get_parent()).expect("positioned in a function");
        let convert = self.module.get_function("carrot_rt_wide_fs_path").expect("Windows path converter exists");
        let error = self.b.build_alloca(i32_ty, "path.error").map_err(llvm_err)?;
        let wide = self
            .call(convert, &[path.into(), len.into(), error.into()])?
            .expect("path conversion returns a pointer")
            .into_pointer_value();
        let invalid = self.b.build_is_null(wide, "no.wide.path").map_err(llvm_err)?;
        let fail = self.block(f, "path.fail");
        let ready = self.block(f, "path.ready");
        self.b.build_conditional_branch(invalid, fail, ready).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        let code = self.b.build_load(i32_ty, error, "path.code").map_err(llvm_err)?.into_int_value();
        if let Some(path) = earlier {
            let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
            self.call(free, &[path.into()])?;
        }
        let status = if let Some(slot) = file_error {
            self.b.build_store(slot, code).map_err(llvm_err)?;
            i32_ty.const_all_ones()
        } else {
            code
        };
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        self.b.position_at_end(ready);
        Ok(wide)
    }

    /// A terminated Windows filesystem path must not truncate at an embedded NUL. The returned buffer is
    /// CRT-allocated, and a null return leaves a Win32 error code in `error`.
    fn windows_fs_path(&mut self) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let ty = ptr_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false);
        let f = self.function("carrot_rt_wide_fs_path", ty);
        let (path, len, error) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let max = usize_ty.const_int(i32::MAX as u64, false);
        let too_long = self.b.build_int_compare(IntPredicate::UGT, len, max, "").map_err(llvm_err)?;
        let limit = self.block(f, "path.limit");
        let check = self.block(f, "path.check");
        let scan = self.block(f, "path.scan");
        let invalid = self.block(f, "path.nul");
        let convert = self.block(f, "path.convert");
        self.b.build_conditional_branch(too_long, limit, check).map_err(llvm_err)?;
        self.b.position_at_end(limit);
        self.b.build_store(error, i32_ty.const_int(u64::from(ERROR_FILENAME_EXCED_RANGE), false)).map_err(llvm_err)?;
        self.b.build_return(Some(&ptr_ty.const_null())).map_err(llvm_err)?;
        self.b.position_at_end(check);
        let empty = self.b.build_int_compare(IntPredicate::EQ, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, convert, scan).map_err(llvm_err)?;
        self.b.position_at_end(scan);
        let memchr =
            libc(self.module, "memchr", ptr_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), usize_ty.into()], false));
        let nul = self
            .call(memchr, &[path.into(), i32_ty.const_zero().into(), len.into()])?
            .expect("memchr returns a pointer")
            .into_pointer_value();
        let embedded = self.b.build_is_not_null(nul, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(embedded, invalid, convert).map_err(llvm_err)?;
        self.b.position_at_end(invalid);
        self.b.build_store(error, i32_ty.const_int(u64::from(ERROR_INVALID_NAME), false)).map_err(llvm_err)?;
        self.b.build_return(Some(&ptr_ty.const_null())).map_err(llvm_err)?;
        self.b.position_at_end(convert);
        let units = self.b.build_alloca(usize_ty, "path.units").map_err(llvm_err)?;
        let wide = self.utf8_to_wide_status(path, len, units, Some(error))?;
        let converted = self.block(f, "path.converted");
        let failed = self.block(f, "path.unconverted");
        let null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, failed, converted).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        self.b.build_return(Some(&ptr_ty.const_null())).map_err(llvm_err)?;
        self.b.position_at_end(converted);
        let count = self.b.build_load(usize_ty, units, "path.count").map_err(llvm_err)?.into_int_value();
        self.windows_long_path(f, wide, count, error)
    }

    /// The end of `windows_fs_path`: returns `wide` as it is, or, when the absolute path has `LONG_PATH_UNITS` or
    /// more, the same path in its `\\?\` form (`\\?\UNC\` for a share), which has no `MAX_PATH` limit (issue #2074).
    ///
    /// A path that starts with `\\?\` or `\??\` already has that form. Another short one is changed only when it is
    /// relative and the current directory makes it long, so `GetFullPathNameW` is asked about relative paths too.
    /// That function also does what the prefix turns off: `/`, `.`, `..`, and trailing dots and spaces.
    fn windows_long_path(
        &mut self,
        f: FunctionValue<'ctx>,
        wide: PointerValue<'ctx>,
        units: IntValue<'ctx>,
        error: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let full_path = libc(
            self.module,
            "GetFullPathNameW",
            i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
        );
        let (keep, inspect, measure, build) = (
            self.block(f, "long.keep"),
            self.block(f, "long.inspect"),
            self.block(f, "long.measure"),
            self.block(f, "long.build"),
        );
        let prefixed = self.block(f, "long.prefixed");
        let short = self.block(f, "long.short");
        let limit = usize_ty.const_int(LONG_PATH_UNITS, false);

        // Four units are read below; a shorter path cannot be absolute with a name in it, and only a current
        // directory near the limit could make it long.
        let four = usize_ty.const_int(4, false);
        let tiny = self.b.build_int_compare(IntPredicate::ULT, units, four, "").map_err(llvm_err)?;
        let empty = self.b.build_int_compare(IntPredicate::EQ, units, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let start = self.block(f, "long.start");
        self.b.build_conditional_branch(empty, keep, start).map_err(llvm_err)?;
        self.b.position_at_end(keep);
        self.b.build_return(Some(&wide)).map_err(llvm_err)?;
        self.b.position_at_end(start);
        self.b.build_conditional_branch(tiny, measure, inspect).map_err(llvm_err)?;

        self.b.position_at_end(inspect);
        let verbatim = self.starts_with_units(wide, "\\\\?\\")?;
        let native = self.starts_with_units(wide, "\\??\\")?;
        let ready = self.b.build_or(verbatim, native, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ready, keep, prefixed).map_err(llvm_err)?;

        self.b.position_at_end(prefixed);
        let long = self.b.build_int_compare(IntPredicate::UGE, units, limit, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(long, measure, short).map_err(llvm_err)?;
        self.b.position_at_end(short);
        let first = self.is_separator_at(wide, 0)?;
        let second = self.is_separator_at(wide, 1)?;
        let third = self.is_separator_at(wide, 2)?;
        let colon = self.unit_is(wide, 1, ':')?;
        let share = self.b.build_and(first, second, "").map_err(llvm_err)?;
        let drive = self.b.build_and(colon, third, "").map_err(llvm_err)?;
        let absolute = self.b.build_or(share, drive, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(absolute, keep, measure).map_err(llvm_err)?;

        // The size with the NUL. Zero is a failure, which the file function then reports for the path as written.
        self.b.position_at_end(measure);
        let null = ptr_ty.const_null();
        let needed = self
            .call(full_path, &[wide.into(), i32_ty.const_zero().into(), null.into(), null.into()])?
            .expect("GetFullPathNameW returns a count")
            .into_int_value();
        let needed = self.b.build_int_z_extend(needed, usize_ty, "long.needed").map_err(llvm_err)?;
        let fits = self.b.build_int_compare(IntPredicate::ULE, needed, limit, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(fits, keep, build).map_err(llvm_err)?;

        // The full path is written after room for the longest prefix, and the prefix is then put right before it.
        self.b.position_at_end(build);
        let room = usize_ty.const_int(LONG_PREFIX_UNITS, false);
        let total = self.b.build_int_add(needed, room, "").map_err(llvm_err)?;
        let bytes = self.b.build_int_mul(total, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let buffer = self.call(malloc, &[bytes.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let (fill, no_memory) = (self.block(f, "long.fill"), self.block(f, "long.oom"));
        let missing = self.b.build_is_null(buffer, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(missing, no_memory, fill).map_err(llvm_err)?;
        self.b.position_at_end(no_memory);
        self.call(free, &[wide.into()])?;
        self.b.build_store(error, i32_ty.const_int(u64::from(ERROR_NOT_ENOUGH_MEMORY), false)).map_err(llvm_err)?;
        self.b.build_return(Some(&null)).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let full = self.offset(buffer, usize_ty.const_int(LONG_PREFIX_UNITS * 2, false))?;
        let capacity = self.b.build_int_truncate(needed, i32_ty, "").map_err(llvm_err)?;
        let written = self
            .call(full_path, &[wide.into(), capacity.into(), full.into(), null.into()])?
            .expect("GetFullPathNameW returns a count")
            .into_int_value();
        let written = self.b.build_int_z_extend(written, usize_ty, "long.written").map_err(llvm_err)?;
        // Another thread may change the current directory between the two calls; then the path stays as written.
        let none = self.b.build_int_compare(IntPredicate::EQ, written, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let grew = self.b.build_int_compare(IntPredicate::UGE, written, needed, "").map_err(llvm_err)?;
        let unusable = self.b.build_or(none, grew, "").map_err(llvm_err)?;
        let (choose, abandon) = (self.block(f, "long.choose"), self.block(f, "long.abandon"));
        self.b.build_conditional_branch(unusable, abandon, choose).map_err(llvm_err)?;
        self.b.position_at_end(abandon);
        self.call(free, &[buffer.into()])?;
        self.b.build_return(Some(&wide)).map_err(llvm_err)?;

        // `C:\x` gets `\\?\`; `\\.\x` becomes `\\?\x`; `\\server\share` becomes `\\?\UNC\server\share`. Each new
        // prefix ends where the kept part starts, and the result is moved to the start of the buffer.
        self.b.position_at_end(choose);
        let share = {
            let first = self.unit_is(full, 0, '\\')?;
            let second = self.unit_is(full, 1, '\\')?;
            self.b.build_and(first, second, "").map_err(llvm_err)?
        };
        let device = {
            let dot = self.unit_is(full, 2, '.')?;
            let end = self.unit_is(full, 3, '\\')?;
            let device = self.b.build_and(dot, end, "").map_err(llvm_err)?;
            self.b.build_and(share, device, "").map_err(llvm_err)?
        };
        let pick = |b: &Builder<'ctx>, device_value: u64, share_value: u64, drive_value: u64| -> GenResult<_> {
            let constant = |n| usize_ty.const_int(n, false);
            let other = b.build_select(share, constant(share_value), constant(drive_value), "").map_err(llvm_err)?;
            let value = b.build_select(device, constant(device_value), other.into_int_value(), "").map_err(llvm_err)?;
            Ok(value.into_int_value())
        };
        let skipped = pick(&self.b, 4, 2, 0)?;
        let prefix_units = pick(&self.b, 4, 8, 4)?;
        let unc = self.wide_literal("\\\\?\\UNC\\");
        let plain = self.wide_literal("\\\\?\\");
        let is_unc = {
            let not_device = self.b.build_not(device, "").map_err(llvm_err)?;
            self.b.build_and(share, not_device, "").map_err(llvm_err)?
        };
        let prefix = self.b.build_select(is_unc, unc, plain, "long.prefix").map_err(llvm_err)?.into_pointer_value();
        let two = usize_ty.const_int(2, false);
        let prefix_bytes = self.b.build_int_mul(prefix_units, two, "").map_err(llvm_err)?;
        let kept = self.b.build_int_sub(written, skipped, "").map_err(llvm_err)?;
        let kept = self.b.build_int_add(kept, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let kept_bytes = self.b.build_int_mul(kept, two, "").map_err(llvm_err)?;
        let from = self.offset(full, self.b.build_int_mul(skipped, two, "").map_err(llvm_err)?)?;
        let to = self.offset(buffer, prefix_bytes)?;
        self.b.build_memmove(to, 1, from, 1, kept_bytes).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.b.build_memcpy(buffer, 1, prefix, 1, prefix_bytes).map_err(|e| format!("LLVM builder error: {e}"))?;
        self.call(free, &[wide.into()])?;
        self.b.build_return(Some(&buffer)).map_err(llvm_err)?;
        Ok(())
    }

    /// Whether the UTF-16 unit at `index` of `text` is `unit`.
    fn unit_is(&mut self, text: PointerValue<'ctx>, index: u64, unit: char) -> GenResult<IntValue<'ctx>> {
        let i16_ty = self.cx.i16_type();
        let at = self.offset(text, self.usize_ty.const_int(index * 2, false))?;
        let value = self.b.build_load(i16_ty, at, "").map_err(llvm_err)?.into_int_value();
        self.b
            .build_int_compare(IntPredicate::EQ, value, i16_ty.const_int(u64::from(u32::from(unit)), false), "")
            .map_err(llvm_err)
    }

    /// Whether the UTF-16 unit at `index` of `text` separates names in a Windows path.
    fn is_separator_at(&mut self, text: PointerValue<'ctx>, index: u64) -> GenResult<IntValue<'ctx>> {
        let backslash = self.unit_is(text, index, '\\')?;
        let slash = self.unit_is(text, index, '/')?;
        self.b.build_or(backslash, slash, "").map_err(llvm_err)
    }

    /// Whether `text`, which has at least as many UTF-16 units as `prefix`, starts with it.
    fn starts_with_units(&mut self, text: PointerValue<'ctx>, prefix: &str) -> GenResult<IntValue<'ctx>> {
        let mut all = self.cx.bool_type().const_all_ones();
        for (index, unit) in prefix.chars().enumerate() {
            let same = self.unit_is(text, index as u64, unit)?;
            all = self.b.build_and(all, same, "").map_err(llvm_err)?;
        }
        Ok(all)
    }

    /// The path bytes copied into a `malloc`ed buffer with a terminating NUL.
    fn cstring_of(
        &mut self,
        ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        malloc: FunctionValue<'ctx>,
    ) -> GenResult<PointerValue<'ctx>> {
        let usize_ty = self.usize_ty;
        let size = self.b.build_int_add(len, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let p = self.call(malloc, &[size.into()])?.expect("malloc returns a pointer").into_pointer_value();
        self.b.build_memcpy(p, 1, ptr, 1, len).map_err(llvm_err)?;
        let end = self.offset(p, len)?;
        self.b.build_store(end, self.i8().const_zero()).map_err(llvm_err)?;
        Ok(p)
    }

    /// `args(out: *List<String>)`: `argv`, program name first, as owned strings.
    fn args(
        &mut self,
        argc_global: PointerValue<'ctx>,
        argv_global: PointerValue<'ctx>,
        alloc_string: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let f = self.function("carrot_rt_args", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let out = Self::ptr_param(f, 0);
        let argc = self.b.build_load(i32_ty, argc_global, "argc").map_err(llvm_err)?.into_int_value();
        let n = self.b.build_int_z_extend(argc, usize_ty, "").map_err(llvm_err)?;
        let argv = self.b.build_load(ptr_ty, argv_global, "argv").map_err(llvm_err)?.into_pointer_value();
        let word = u64::from(self.usize_ty.get_bit_width() / 8);
        let elem_size = 3 * word;
        let bytes = self.b.build_int_mul(n, usize_ty.const_int(elem_size, false), "").map_err(llvm_err)?;
        let base = self.call_rt_alloc(bytes)?;
        let header = self.block(f, "args.cond");
        let body = self.block(f, "args.body");
        let exit = self.block(f, "args.end");
        let index = self.b.build_alloca(usize_ty, "args.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(header);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let go = self.b.build_int_compare(IntPredicate::ULT, i, n, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(go, body, exit).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, argv, &[i], "arg.ptr") }.map_err(llvm_err)?;
        let cstr = self.b.build_load(ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        let len = self.call(strlen, &[cstr.into()])?.expect("strlen returns a size").into_int_value();
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, base, &[i], "arg") }.map_err(llvm_err)?;
        self.call(alloc_string, &[elem.into(), cstr.into(), len.into()])?;
        let next = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(header).map_err(llvm_err)?;
        self.b.position_at_end(exit);
        let f0 = self.b.build_struct_gep(self.string_ty, out, 0, "").map_err(llvm_err)?;
        let f1 = self.b.build_struct_gep(self.string_ty, out, 1, "").map_err(llvm_err)?;
        let f2 = self.b.build_struct_gep(self.string_ty, out, 2, "").map_err(llvm_err)?;
        self.b.build_store(f0, base).map_err(llvm_err)?;
        self.b.build_store(f1, n).map_err(llvm_err)?;
        self.b.build_store(f2, n).map_err(llvm_err)?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `clock(kind: i32) -> i64`: nanoseconds from a system clock. Kind 0 is the real-time clock, counted from the
    /// Unix epoch (`clock_gettime(CLOCK_REALTIME)`, `GetSystemTimePreciseAsFileTime` on Windows); any other kind is
    /// the monotonic clock, counted from an unspecified start (`clock_gettime(CLOCK_MONOTONIC)`,
    /// `QueryPerformanceCounter` on Windows). An `i64` of nanoseconds covers the years 1678 to 2262.
    fn clock(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, i32_ty, i64_ty) = (self.ptr_ty, self.i32(), self.i64());
        let f = self.function("carrot_rt_clock", i64_ty.fn_type(&[i32_ty.into()], false));
        let kind = Self::int_param(f, 0);
        if self.browser {
            let float = self.cx.f64_type();
            let clock = crate::browserrt::import(self.cx, self.module, "clock", float.fn_type(&[i32_ty.into()], false));
            let ms = self.call(clock, &[kind.into()])?.expect("clock returns milliseconds").into_float_value();
            let ns = self.b.build_float_mul(ms, float.const_float(1_000_000.0), "ns").map_err(llvm_err)?;
            // Clamp at the i64 nanosecond boundary instead of invoking the undefined float-to-int conversion.
            let sat = libc(self.module, "llvm.fptosi.sat.i64.f64", i64_ty.fn_type(&[float.into()], false));
            let ns = self.call(sat, &[ns.into()])?.expect("conversion returns nanoseconds");
            self.b.build_return(Some(&ns)).map_err(llvm_err)?;
            return Ok(f);
        }
        let buf = self.b.build_alloca(i64_ty.array_type(2), "clock.buf").map_err(llvm_err)?;
        let nanos_per_second = i64_ty.const_int(1_000_000_000, false);
        let is_real = self.b.build_int_compare(IntPredicate::EQ, kind, i32_ty.const_zero(), "").map_err(llvm_err)?;
        if self.windows {
            let real = self.block(f, "clock.real");
            let mono = self.block(f, "clock.mono");
            self.b.build_conditional_branch(is_real, real, mono).map_err(llvm_err)?;
            self.b.position_at_end(real);
            let void_ty = self.cx.void_type();
            let precise = libc(self.module, "GetSystemTimePreciseAsFileTime", void_ty.fn_type(&[ptr_ty.into()], false));
            self.call(precise, &[buf.into()])?;
            let ticks = self.b.build_load(i64_ty, buf, "").map_err(llvm_err)?.into_int_value();
            // 100 ns ticks since 1601-01-01; the Unix epoch is 116444736000000000 ticks later.
            let since_epoch =
                self.b.build_int_sub(ticks, i64_ty.const_int(116_444_736_000_000_000, false), "").map_err(llvm_err)?;
            let nanos = self.b.build_int_mul(since_epoch, i64_ty.const_int(100, false), "").map_err(llvm_err)?;
            self.b.build_return(Some(&nanos)).map_err(llvm_err)?;
            self.b.position_at_end(mono);
            let counter_fn = libc(self.module, "QueryPerformanceCounter", i32_ty.fn_type(&[ptr_ty.into()], false));
            let frequency_fn = libc(self.module, "QueryPerformanceFrequency", i32_ty.fn_type(&[ptr_ty.into()], false));
            let freq_buf = self.b.build_alloca(i64_ty, "clock.freq").map_err(llvm_err)?;
            self.call(counter_fn, &[buf.into()])?;
            self.call(frequency_fn, &[freq_buf.into()])?;
            let counter = self.b.build_load(i64_ty, buf, "").map_err(llvm_err)?.into_int_value();
            let frequency = self.b.build_load(i64_ty, freq_buf, "").map_err(llvm_err)?.into_int_value();
            // `counter * 1e9 / frequency` without the overflow of the product: whole seconds, then the remainder.
            let seconds = self.b.build_int_unsigned_div(counter, frequency, "").map_err(llvm_err)?;
            let rest = self.b.build_int_unsigned_rem(counter, frequency, "").map_err(llvm_err)?;
            let whole = self.b.build_int_mul(seconds, nanos_per_second, "").map_err(llvm_err)?;
            let scaled = self.b.build_int_mul(rest, nanos_per_second, "").map_err(llvm_err)?;
            let part = self.b.build_int_unsigned_div(scaled, frequency, "").map_err(llvm_err)?;
            let nanos = self.b.build_int_add(whole, part, "").map_err(llvm_err)?;
            self.b.build_return(Some(&nanos)).map_err(llvm_err)?;
        } else if self.wasi {
            // WASI clockid_t is a pointer to a libc-owned clock selector. The native
            // integer clock IDs are not valid WebAssembly addresses.
            let real = self.module.add_global(self.i8(), None, "_CLOCK_REALTIME");
            let mono = self.module.add_global(self.i8(), None, "_CLOCK_MONOTONIC");
            let id = self
                .b
                .build_select(is_real, real.as_pointer_value(), mono.as_pointer_value(), "clock.id")
                .map_err(llvm_err)?;
            let clock_gettime =
                libc(self.module, "clock_gettime", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            // An unsupported clock must not leave the result reading uninitialized storage.
            self.b.build_store(buf, i64_ty.array_type(2).const_zero()).map_err(llvm_err)?;
            self.call(clock_gettime, &[id.into(), buf.into()])?;
            let seconds = self.b.build_load(i64_ty, buf, "").map_err(llvm_err)?.into_int_value();
            let at = self.offset(buf, self.usize_ty.const_int(8, false))?;
            let fraction = self.b.build_load(i32_ty, at, "").map_err(llvm_err)?.into_int_value();
            let fraction = self.b.build_int_z_extend(fraction, i64_ty, "").map_err(llvm_err)?;
            let whole = self.b.build_int_mul(seconds, nanos_per_second, "").map_err(llvm_err)?;
            let nanos = self.b.build_int_add(whole, fraction, "").map_err(llvm_err)?;
            self.b.build_return(Some(&nanos)).map_err(llvm_err)?;
        } else {
            // Darwin uses 6, while glibc and bionic use 1. Never choose by the compiler's host.
            let monotonic = if self.darwin { 6 } else { 1 };
            self.b.build_store(buf, i64_ty.array_type(2).const_zero()).map_err(llvm_err)?;
            let id = self
                .b
                .build_select(is_real, i32_ty.const_zero(), i32_ty.const_int(monotonic, false), "")
                .map_err(llvm_err)?;
            let clock_gettime =
                libc(self.module, "clock_gettime", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false));
            self.call(clock_gettime, &[id.into(), buf.into()])?;
            let seconds = self.b.build_load(i64_ty, buf, "").map_err(llvm_err)?.into_int_value();
            let at = self.offset(buf, self.usize_ty.const_int(8, false))?;
            let fraction = self.b.build_load(i64_ty, at, "").map_err(llvm_err)?.into_int_value();
            let whole = self.b.build_int_mul(seconds, nanos_per_second, "").map_err(llvm_err)?;
            let nanos = self.b.build_int_add(whole, fraction, "").map_err(llvm_err)?;
            self.b.build_return(Some(&nanos)).map_err(llvm_err)?;
        }
        Ok(f)
    }

    /// `entropy() -> i64`: 64 random bits from the operating system (`getentropy`, `rand_s` on Windows). If the
    /// system refuses, the bits come from the real-time clock instead, so a seed is never a constant.
    fn entropy(&mut self, clock: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, i32_ty, i64_ty) = (self.ptr_ty, self.i32(), self.i64());
        let f = self.function("carrot_rt_entropy", i64_ty.fn_type(&[], false));
        let buf = self.b.build_alloca(i64_ty, "entropy.buf").map_err(llvm_err)?;
        self.b.build_store(buf, i64_ty.const_zero()).map_err(llvm_err)?;
        let status = if self.browser {
            let entropy = crate::browserrt::import(
                self.cx,
                self.module,
                "entropy",
                i32_ty.fn_type(&[ptr_ty.into(), self.usize_ty.into()], false),
            );
            self.call(entropy, &[buf.into(), self.usize_ty.const_int(8, false).into()])?
                .expect("entropy returns a status")
                .into_int_value()
        } else if self.windows {
            // `rand_s` writes 32 bits at a time and returns an errno value, zero for success.
            let rand_s = libc(self.module, "rand_s", i32_ty.fn_type(&[ptr_ty.into()], false));
            let high = self.call(rand_s, &[buf.into()])?.expect("rand_s returns a status").into_int_value();
            let at = self.offset(buf, self.usize_ty.const_int(4, false))?;
            let low = self.call(rand_s, &[at.into()])?.expect("rand_s returns a status").into_int_value();
            self.b.build_or(high, low, "").map_err(llvm_err)?
        } else {
            let getentropy =
                libc(self.module, "getentropy", i32_ty.fn_type(&[ptr_ty.into(), self.usize_ty.into()], false));
            self.call(getentropy, &[buf.into(), self.usize_ty.const_int(8, false).into()])?
                .expect("getentropy returns a status")
                .into_int_value()
        };
        let ok = self.b.build_int_compare(IntPredicate::EQ, status, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let good = self.block(f, "entropy.ok");
        let fallback = self.block(f, "entropy.fallback");
        self.b.build_conditional_branch(ok, good, fallback).map_err(llvm_err)?;
        self.b.position_at_end(good);
        let bits = self.b.build_load(i64_ty, buf, "").map_err(llvm_err)?;
        self.b.build_return(Some(&bits)).map_err(llvm_err)?;
        self.b.position_at_end(fallback);
        let now = self.call(clock, &[i32_ty.const_zero().into()])?.expect("clock returns nanoseconds");
        self.b.build_return(Some(&now)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `sleep(nanos: i64)`: suspends the calling thread for about `nanos` nanoseconds (`nanosleep`, `Sleep` in whole
    /// milliseconds rounded up on Windows). A signal can end the Unix sleep early.
    fn sleep(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, i32_ty, i64_ty) = (self.ptr_ty, self.i32(), self.i64());
        let f = self.function("carrot_rt_sleep", self.cx.void_type().fn_type(&[i64_ty.into()], false));
        let nanos = Self::int_param(f, 0);
        if self.windows {
            let millis_unit = i64_ty.const_int(1_000_000, false);
            let rounded = self.b.build_int_add(nanos, i64_ty.const_int(999_999, false), "").map_err(llvm_err)?;
            let millis = self.b.build_int_unsigned_div(rounded, millis_unit, "").map_err(llvm_err)?;
            let millis = self.b.build_int_truncate(millis, i32_ty, "").map_err(llvm_err)?;
            let sleep = libc(self.module, "Sleep", self.cx.void_type().fn_type(&[i32_ty.into()], false));
            self.call(sleep, &[millis.into()])?;
        } else {
            let buf = self.b.build_alloca(i64_ty.array_type(2), "sleep.buf").map_err(llvm_err)?;
            let per_second = i64_ty.const_int(1_000_000_000, false);
            let seconds = self.b.build_int_unsigned_div(nanos, per_second, "").map_err(llvm_err)?;
            let fraction = self.b.build_int_unsigned_rem(nanos, per_second, "").map_err(llvm_err)?;
            self.b.build_store(buf, seconds).map_err(llvm_err)?;
            let at = self.offset(buf, self.usize_ty.const_int(8, false))?;
            if self.wasi {
                // tv_sec is time_t (i64); tv_nsec is C long (i32), followed by padding.
                let fraction = self.b.build_int_truncate(fraction, i32_ty, "").map_err(llvm_err)?;
                self.b.build_store(at, fraction).map_err(llvm_err)?;
            } else {
                self.b.build_store(at, fraction).map_err(llvm_err)?;
            }
            let nanosleep = libc(self.module, "nanosleep", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            self.call(nanosleep, &[buf.into(), ptr_ty.const_null().into()])?;
        }
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `exit(code: i32)`: ends the process.
    fn exit(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let ty = self.cx.void_type().fn_type(&[self.i32().into()], false);
        if self.browser {
            let exit = self.function("carrot_rt_browser_exit", ty);
            self.mark_noreturn(exit);
            let flush = self.module.get_function("carrot_rt_flush_locked").expect("runtime flush exists");
            self.call(flush, &[])?;
            let host = crate::browserrt::import(self.cx, self.module, "exit", ty);
            self.call(host, &[Self::int_param(exit, 0).into()])?;
            self.b.build_unreachable().map_err(llvm_err)?;
            return Ok(exit);
        }
        let exit = libc(self.module, "exit", ty);
        self.mark_noreturn(exit);
        Ok(exit)
    }

    /// `run(command, command_len, err: *i32) -> i32`: runs the command through the system shell. The result is
    /// -1 when the shell could not start, with the OS error code in `err`, and the command's exit code otherwise.
    fn run_command(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let system = platform::system(self.cx, self.module);
        let params = [ptr_ty.into(), usize_ty.into(), ptr_ty.into()];
        let f = self.function("carrot_rt_run", i32_ty.fn_type(&params, false));
        let err = Self::ptr_param(f, 2);
        self.b.build_store(err, i32_ty.const_zero()).map_err(llvm_err)?;
        let cpath = self.cstring_of(Self::ptr_param(f, 0), Self::int_param(f, 1), malloc)?;
        let status = self.call(system, &[cpath.into()])?.expect("system returns a status").into_int_value();
        let minus_one = i32_ty.const_all_ones();
        let failed = self.b.build_int_compare(IntPredicate::EQ, status, minus_one, "").map_err(llvm_err)?;
        let code = self.last_error(true)?;
        let error = self.b.build_select(failed, code, i32_ty.const_zero(), "run.error").map_err(llvm_err)?;
        self.b.build_store(err, error).map_err(llvm_err)?;
        self.call(free, &[cpath.into()])?;
        let decode = platform::system_decode_status(self.cx, self.module, self.windows)?;
        let result = self.call(decode, &[status.into()])?.expect("status decode returns i32").into_int_value();
        self.b.build_return(Some(&result)).map_err(llvm_err)?;
        Ok(f)
    }

    // ----- child processes and pipes ---------------------------------------------------

    /// `env_list(out: *List<String>)`: every environment entry as `NAME=VALUE`.
    fn env_list(&mut self, alloc_string: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_env_list", void.fn_type(&[ptr_ty.into()], false));
        let out = Self::ptr_param(f, 0);
        let word = u64::from(self.usize_ty.get_bit_width() / 8);
        let elem_size = 3 * word;
        if self.windows {
            let get = libc(self.module, "GetEnvironmentStringsW", ptr_ty.fn_type(&[], false));
            let release = libc(self.module, "FreeEnvironmentStringsW", i32_ty.fn_type(&[ptr_ty.into()], false));
            let wcslen = libc(self.module, "wcslen", usize_ty.fn_type(&[ptr_ty.into()], false));
            let free = libc(self.module, "free", void.fn_type(&[ptr_ty.into()], false));
            let block = self.call(get, &[])?.expect("GetEnvironmentStringsW returns a block").into_pointer_value();
            let cursor = self.b.build_alloca(ptr_ty, "env.cursor").map_err(llvm_err)?;
            self.b.build_store(cursor, block).map_err(llvm_err)?;
            let count = self.b.build_alloca(usize_ty, "env.count").map_err(llvm_err)?;
            self.b.build_store(count, usize_ty.const_zero()).map_err(llvm_err)?;
            let head = self.block(f, "env.count.head");
            let body = self.block(f, "env.count.body");
            let counted = self.block(f, "env.count.done");
            self.b.build_unconditional_branch(head).map_err(llvm_err)?;
            self.b.position_at_end(head);
            let c = self.b.build_load(ptr_ty, cursor, "").map_err(llvm_err)?.into_pointer_value();
            let first = self.b.build_load(self.cx.i16_type(), c, "first").map_err(llvm_err)?.into_int_value();
            let end = self
                .b
                .build_int_compare(IntPredicate::EQ, first, self.cx.i16_type().const_zero(), "")
                .map_err(llvm_err)?;
            self.b.build_conditional_branch(end, counted, body).map_err(llvm_err)?;
            self.b.position_at_end(body);
            let units = self.call(wcslen, &[c.into()])?.expect("wcslen returns a length").into_int_value();
            let next_units = self.b.build_int_add(units, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            let step = self.b.build_int_mul(next_units, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
            let next = self.offset(c, step)?;
            self.b.build_store(cursor, next).map_err(llvm_err)?;
            let n = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
            let n2 = self.b.build_int_add(n, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            self.b.build_store(count, n2).map_err(llvm_err)?;
            self.b.build_unconditional_branch(head).map_err(llvm_err)?;

            self.b.position_at_end(counted);
            let capacity = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
            let elems = self.max_usize(capacity, usize_ty.const_int(1, false))?;
            let bytes = self.b.build_int_mul(elems, usize_ty.const_int(elem_size, false), "").map_err(llvm_err)?;
            let base = self.call_rt_alloc(bytes)?;
            self.b.build_store(cursor, block).map_err(llvm_err)?;
            let placed = self.b.build_alloca(usize_ty, "env.placed").map_err(llvm_err)?;
            self.b.build_store(placed, usize_ty.const_zero()).map_err(llvm_err)?;
            let fill = self.block(f, "env.fill.head");
            let fill_body = self.block(f, "env.fill.body");
            let copy = self.block(f, "env.fill.copy");
            let skip = self.block(f, "env.fill.skip");
            let filled = self.block(f, "env.fill.done");
            self.b.build_unconditional_branch(fill).map_err(llvm_err)?;
            self.b.position_at_end(fill);
            let c = self.b.build_load(ptr_ty, cursor, "").map_err(llvm_err)?.into_pointer_value();
            let first = self.b.build_load(self.cx.i16_type(), c, "first").map_err(llvm_err)?.into_int_value();
            let end = self
                .b
                .build_int_compare(IntPredicate::EQ, first, self.cx.i16_type().const_zero(), "")
                .map_err(llvm_err)?;
            self.b.build_conditional_branch(end, filled, fill_body).map_err(llvm_err)?;
            self.b.position_at_end(fill_body);
            let units = self.call(wcslen, &[c.into()])?.expect("wcslen returns a length").into_int_value();
            let byte_len = self.b.build_alloca(usize_ty, "env.bytes").map_err(llvm_err)?;
            let data = self.wide_to_utf8(c, units, byte_len)?;
            let null = self.b.build_is_null(data, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(null, skip, copy).map_err(llvm_err)?;
            self.b.position_at_end(copy);
            let i = self.b.build_load(usize_ty, placed, "").map_err(llvm_err)?.into_int_value();
            let elem =
                unsafe { self.b.build_in_bounds_gep(self.string_ty, base, &[i], "env.elem") }.map_err(llvm_err)?;
            let len = self.b.build_load(usize_ty, byte_len, "").map_err(llvm_err)?.into_int_value();
            self.call(alloc_string, &[elem.into(), data.into(), len.into()])?;
            self.call(free, &[data.into()])?;
            let i2 = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            self.b.build_store(placed, i2).map_err(llvm_err)?;
            self.b.build_unconditional_branch(skip).map_err(llvm_err)?;
            self.b.position_at_end(skip);
            let c = self.b.build_load(ptr_ty, cursor, "").map_err(llvm_err)?.into_pointer_value();
            let units = self.call(wcslen, &[c.into()])?.expect("wcslen returns a length").into_int_value();
            let next_units = self.b.build_int_add(units, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            let step = self.b.build_int_mul(next_units, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
            let next = self.offset(c, step)?;
            self.b.build_store(cursor, next).map_err(llvm_err)?;
            self.b.build_unconditional_branch(fill).map_err(llvm_err)?;
            self.b.position_at_end(filled);
            self.call(release, &[block.into()])?;
            let len = self.b.build_load(usize_ty, placed, "").map_err(llvm_err)?.into_int_value();
            self.store_string_list(out, base, len, elems)?;
            self.b.build_return(None).map_err(llvm_err)?;
            return Ok(f);
        }

        let environ = self.environ_global();
        let entries = self.b.build_load(ptr_ty, environ, "environ").map_err(llvm_err)?.into_pointer_value();
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let index = self.b.build_alloca(usize_ty, "env.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let count = self.b.build_alloca(usize_ty, "env.count").map_err(llvm_err)?;
        self.b.build_store(count, usize_ty.const_zero()).map_err(llvm_err)?;
        let head = self.block(f, "env.count.head");
        let body = self.block(f, "env.count.body");
        let counted = self.block(f, "env.count.done");
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(head);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, entries, &[i], "env.slot") }.map_err(llvm_err)?;
        let entry = self.b.build_load(ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        let end = self.b.build_is_null(entry, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(end, counted, body).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let i2 = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, i2).map_err(llvm_err)?;
        let n = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
        let n2 = self.b.build_int_add(n, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(count, n2).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;

        self.b.position_at_end(counted);
        let capacity = self.b.build_load(usize_ty, count, "").map_err(llvm_err)?.into_int_value();
        let elems = self.max_usize(capacity, usize_ty.const_int(1, false))?;
        let bytes = self.b.build_int_mul(elems, usize_ty.const_int(elem_size, false), "").map_err(llvm_err)?;
        let base = self.call_rt_alloc(bytes)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let fill = self.block(f, "env.fill.head");
        let fill_body = self.block(f, "env.fill.body");
        let filled = self.block(f, "env.fill.done");
        self.b.build_unconditional_branch(fill).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, capacity, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, fill_body, filled).map_err(llvm_err)?;
        self.b.position_at_end(fill_body);
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, entries, &[i], "env.slot") }.map_err(llvm_err)?;
        let entry = self.b.build_load(ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        let len = self.call(strlen, &[entry.into()])?.expect("strlen returns a length").into_int_value();
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, base, &[i], "env.elem") }.map_err(llvm_err)?;
        self.call(alloc_string, &[elem.into(), entry.into(), len.into()])?;
        let i2 = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, i2).map_err(llvm_err)?;
        self.b.build_unconditional_branch(fill).map_err(llvm_err)?;
        self.b.position_at_end(filled);
        self.store_string_list(out, base, capacity, elems)?;
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// The `environ` global: the process environment as a null-terminated array of C strings.
    fn environ_global(&mut self) -> PointerValue<'ctx> {
        self.module
            .get_global("environ")
            .unwrap_or_else(|| {
                let g = self.module.add_global(self.ptr_ty, None, "environ");
                g.set_linkage(Linkage::External);
                g
            })
            .as_pointer_value()
    }

    /// Stores a `{ ptr, len, cap }` list header at `out`.
    fn store_string_list(
        &mut self,
        out: PointerValue<'ctx>,
        ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        cap: IntValue<'ctx>,
    ) -> GenResult<()> {
        let f0 = self.b.build_struct_gep(self.string_ty, out, 0, "").map_err(llvm_err)?;
        let f1 = self.b.build_struct_gep(self.string_ty, out, 1, "").map_err(llvm_err)?;
        let f2 = self.b.build_struct_gep(self.string_ty, out, 2, "").map_err(llvm_err)?;
        self.b.build_store(f0, ptr).map_err(llvm_err)?;
        self.b.build_store(f1, len).map_err(llvm_err)?;
        self.b.build_store(f2, cap).map_err(llvm_err)?;
        Ok(())
    }

    fn max_usize(&self, a: IntValue<'ctx>, b: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let bigger = self.b.build_int_compare(IntPredicate::UGT, a, b, "").map_err(llvm_err)?;
        self.b.build_select(bigger, a, b, "").map_err(llvm_err).map(|v| v.into_int_value())
    }

    /// Loads a condition from an `i8` slot. The runtime's own flags are bytes, not the compiler's `i1` drop
    /// flags.
    fn load_flag(&self, slot: PointerValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let byte = self.b.build_load(self.i8(), slot, "").map_err(llvm_err)?.into_int_value();
        self.b.build_int_compare(IntPredicate::NE, byte, self.i8().const_zero(), "").map_err(llvm_err)
    }

    /// A Win32 `BOOL` (an `i32` that is zero or not) as a branch condition.
    fn truthy(&self, value: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let zero = value.get_type().const_zero();
        self.b.build_int_compare(IntPredicate::NE, value, zero, "").map_err(llvm_err)
    }

    /// Whether any argument or environment entry in `list` contains a NUL byte.
    fn any_nul(
        &mut self,
        list: PointerValue<'ctx>,
        count: IntValue<'ctx>,
        initial: IntValue<'ctx>,
    ) -> GenResult<IntValue<'ctx>> {
        let usize_ty = self.usize_ty;
        let f = self.b.get_insert_block().and_then(|b| b.get_parent()).expect("positioned in a function");
        let index = self.b.build_alloca(usize_ty, "nul.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let acc = self.b.build_alloca(self.i8(), "nul.acc").map_err(llvm_err)?;
        let initial = self.b.build_int_z_extend(initial, self.i8(), "").map_err(llvm_err)?;
        self.b.build_store(acc, initial).map_err(llvm_err)?;
        let head = self.block(f, "nul.head");
        let body = self.block(f, "nul.body");
        let done = self.block(f, "nul.done");
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(head);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, count, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, body, done).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, list, &[i], "nul.elem") }.map_err(llvm_err)?;
        let (ptr, len) = self.text_parts(elem)?;
        let found = self.has_byte(ptr, len, 0)?;
        let prev = self.b.build_load(self.i8(), acc, "").map_err(llvm_err)?.into_int_value();
        let found = self.b.build_int_z_extend(found, self.i8(), "").map_err(llvm_err)?;
        let next = self.b.build_or(prev, found, "").map_err(llvm_err)?;
        self.b.build_store(acc, next).map_err(llvm_err)?;
        let i2 = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, i2).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(done);
        let result = self.b.build_load(self.i8(), acc, "nul.result").map_err(llvm_err)?.into_int_value();
        self.b.build_int_compare(IntPredicate::NE, result, self.i8().const_zero(), "").map_err(llvm_err)
    }

    /// Frees a `malloc`ed array of C strings.
    fn free_cstring_array(
        &mut self,
        f: FunctionValue<'ctx>,
        array: PointerValue<'ctx>,
        count: IntValue<'ctx>,
        free: FunctionValue<'ctx>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty) = (self.usize_ty, self.ptr_ty);
        let index = self.b.build_alloca(usize_ty, "free.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let head = self.block(f, "free.head");
        let body = self.block(f, "free.body");
        let done = self.block(f, "free.done");
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(head);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, count, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, body, done).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, array, &[i], "free.slot") }.map_err(llvm_err)?;
        let entry = self.b.build_load(ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[entry.into()])?;
        let i2 = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, i2).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(done);
        Ok(())
    }

    /// Frees `array` and its entries when the array was allocated (`slot` holds null otherwise).
    fn free_cstring_array_if_present(
        &mut self,
        f: FunctionValue<'ctx>,
        slot: PointerValue<'ctx>,
        count: IntValue<'ctx>,
        free: FunctionValue<'ctx>,
    ) -> GenResult<()> {
        let array = self.b.build_load(self.ptr_ty, slot, "").map_err(llvm_err)?.into_pointer_value();
        let null = self.b.build_is_null(array, "").map_err(llvm_err)?;
        let go = self.block(f, "free.present");
        let done = self.block(f, "free.present.done");
        self.b.build_conditional_branch(null, done, go).map_err(llvm_err)?;
        self.b.position_at_end(go);
        self.free_cstring_array(f, array, count, free)?;
        self.call(free, &[array.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        Ok(())
    }

    /// `process_spawn`: starts a child without a shell.
    /// Creates a pipe for the launchers. Both ends are close-on-exec and above the standard streams.
    /// On Darwin the descriptor lock covers pipe creation and setting FD_CLOEXEC. The fork wrapper
    /// takes the same lock only for the fork itself.
    fn process_pipe(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, ptr_ty) = (self.i32(), self.ptr_ty);
        let f = self.function("carrot_rt_process_pipe", i32_ty.fn_type(&[ptr_ty.into()], false));
        if self.windows {
            self.b.build_return(Some(&i32_ty.const_int(50, false))).map_err(llvm_err)?; // ERROR_NOT_SUPPORTED
            return Ok(f);
        }
        let out = Self::ptr_param(f, 0);
        let flags = i32_ty.const_int(0x80000, false); // Linux O_CLOEXEC
        let result = if self.darwin {
            self.lock_global("carrot_rt_process_fd_lock")?;
            let pipe = libc(self.module, "pipe", i32_ty.fn_type(&[ptr_ty.into()], false));
            self.call(pipe, &[out.into()])?
        } else {
            let pipe2 = libc(self.module, "pipe2", i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], false));
            self.call(pipe2, &[out.into(), flags.into()])?
        };
        let status = result.expect("pipe returns an int").into_int_value();
        let zero = i32_ty.const_zero();
        let created = self.block(f, "pipe.created");
        let failed = self.block(f, "pipe.failed");
        let cleanup = self.block(f, "pipe.cleanup");
        let error = self.block(f, "pipe.error");
        let bad = self.truthy(status)?;
        self.b.build_conditional_branch(bad, failed, created).map_err(llvm_err)?;

        self.b.position_at_end(created);
        let slots = [out, self.offset(out, self.usize_ty.const_int(4, false))?];
        let fcntl = libc(self.module, "fcntl", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], true));
        let close = platform::close(self.cx, self.module, self.windows)?;
        for slot in slots {
            let fd = self.b.build_load(i32_ty, slot, "").map_err(llvm_err)?.into_int_value();
            let three = i32_ty.const_int(3, false);
            let low = self.b.build_int_compare(IntPredicate::SLT, fd, three, "").map_err(llvm_err)?;
            let duplicate = self.block(f, "pipe.duplicate");
            let keep = self.block(f, "pipe.keep");
            let done = self.block(f, "pipe.fd.done");
            self.b.build_conditional_branch(low, duplicate, keep).map_err(llvm_err)?;
            self.b.position_at_end(duplicate);
            let dup_flag = i32_ty.const_int(if self.darwin { 67 } else { 1030 }, false); // F_DUPFD_CLOEXEC
            let copied = self
                .call(fcntl, &[fd.into(), dup_flag.into(), three.into()])?
                .expect("fcntl returns a descriptor")
                .into_int_value();
            let bad = self.b.build_int_compare(IntPredicate::SLT, copied, zero, "").map_err(llvm_err)?;
            let replace = self.block(f, "pipe.replace");
            self.b.build_conditional_branch(bad, cleanup, replace).map_err(llvm_err)?;
            self.b.position_at_end(replace);
            self.b.build_store(slot, copied).map_err(llvm_err)?;
            self.call(close, &[fd.into()])?;
            self.b.build_unconditional_branch(done).map_err(llvm_err)?;
            self.b.position_at_end(keep);
            if self.darwin {
                let setfd = i32_ty.const_int(2, false);
                let cloexec = i32_ty.const_int(1, false);
                let rc = self
                    .call(fcntl, &[fd.into(), setfd.into(), cloexec.into()])?
                    .expect("fcntl returns a status")
                    .into_int_value();
                let bad = self.truthy(rc)?;
                self.b.build_conditional_branch(bad, cleanup, done).map_err(llvm_err)?;
            } else {
                self.b.build_unconditional_branch(done).map_err(llvm_err)?;
            }
            self.b.position_at_end(done);
        }
        if self.darwin {
            self.unlock_global("carrot_rt_process_fd_lock")?;
        }
        self.b.build_return(Some(&zero)).map_err(llvm_err)?;

        self.b.position_at_end(cleanup);
        let cleanup_code = self.last_error(true)?;
        for slot in slots {
            let fd = self.b.build_load(i32_ty, slot, "").map_err(llvm_err)?;
            self.call(close, &[fd.into()])?;
        }
        self.b.build_unconditional_branch(error).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        let create_code = self.last_error(true)?;
        self.b.build_unconditional_branch(error).map_err(llvm_err)?;
        self.b.position_at_end(error);
        let code = self.b.build_phi(i32_ty, "pipe.error.code").map_err(llvm_err)?;
        code.add_incoming(&[(&cleanup_code, cleanup), (&create_code, failed)]);
        if self.darwin {
            self.unlock_global("carrot_rt_process_fd_lock")?;
        }
        self.b.build_return(Some(&code.as_basic_value())).map_err(llvm_err)?;
        Ok(f)
    }

    fn process_fork(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let i32_ty = self.i32();
        let f = self.function("carrot_rt_process_fork", i32_ty.fn_type(&[], false));
        if self.windows {
            self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;
            return Ok(f);
        }
        let fork = libc(self.module, "fork", i32_ty.fn_type(&[], false));
        if self.darwin {
            self.lock_global("carrot_rt_process_fd_lock")?;
        }
        let pid = self.call(fork, &[])?.expect("fork returns a pid");
        if self.darwin {
            self.unlock_global("carrot_rt_process_fd_lock")?;
        }
        self.b.build_return(Some(&pid)).map_err(llvm_err)?;
        Ok(f)
    }

    fn process_spawn(
        &mut self,
        pipe: FunctionValue<'ctx>,
        fork: FunctionValue<'ctx>,
    ) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let f = self.function(
            "carrot_rt_process_spawn",
            i32_ty.fn_type(
                &[
                    ptr_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    usize_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    usize_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                ],
                false,
            ),
        );
        let program = Self::ptr_param(f, 0);
        let program_len = Self::int_param(f, 1);
        let args = Self::ptr_param(f, 2);
        let args_len = Self::int_param(f, 3);
        let env = Self::ptr_param(f, 4);
        let env_len = Self::int_param(f, 5);
        let cwd = Self::ptr_param(f, 6);
        let cwd_len = Self::int_param(f, 7);
        let cmdline = Self::ptr_param(f, 8);
        let cmdline_len = Self::int_param(f, 9);
        let stdin_mode = Self::int_param(f, 10);
        let stdout_mode = Self::int_param(f, 11);
        let stderr_mode = Self::int_param(f, 12);
        let session = Self::int_param(f, 13);
        let startup = Self::int_param(f, 14);
        let inherit = Self::int_param(f, 15);
        let out = Self::ptr_param(f, 16);
        // Output already written must reach the stream before the child writes to it. The checked flush holds the
        // output lock, so it cannot race another thread's buffered write (issue #2259).
        if let Some(flush) = self.module.get_function("carrot_rt_flush_checked") {
            self.call(flush, &[])?;
        }
        let mut bad = self.has_byte(program, program_len, 0)?;
        let other = self.has_byte(cwd, cwd_len, 0)?;
        bad = self.b.build_or(bad, other, "").map_err(llvm_err)?;
        let other = self.has_byte(cmdline, cmdline_len, 0)?;
        bad = self.b.build_or(bad, other, "").map_err(llvm_err)?;
        bad = self.any_nul(args, args_len, bad)?;
        bad = self.any_nul(env, env_len, bad)?;
        let reject = self.block(f, "spawn.reject");
        let start = self.block(f, "spawn.start");
        self.b.build_conditional_branch(bad, reject, start).map_err(llvm_err)?;
        self.b.position_at_end(reject);
        self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;
        self.b.position_at_end(start);
        if self.windows {
            self.process_spawn_windows(
                f,
                program,
                program_len,
                args,
                args_len,
                env,
                env_len,
                cwd,
                cwd_len,
                cmdline,
                cmdline_len,
                stdin_mode,
                stdout_mode,
                stderr_mode,
                session,
                startup,
                inherit,
                out,
            )?;
        } else {
            self.process_spawn_unix(
                f,
                pipe,
                fork,
                program,
                program_len,
                args,
                args_len,
                env,
                env_len,
                cwd,
                cwd_len,
                stdin_mode,
                stdout_mode,
                stderr_mode,
                session,
                out,
            )?;
        }
        Ok(f)
    }

    /// `process_spawn` on Unix: pipes, `fork`, and `execvp`, with the child's environment replacing `environ`.
    #[allow(clippy::too_many_arguments)]
    fn process_spawn_unix(
        &mut self,
        f: FunctionValue<'ctx>,
        pipe: FunctionValue<'ctx>,
        fork: FunctionValue<'ctx>,
        program: PointerValue<'ctx>,
        program_len: IntValue<'ctx>,
        args: PointerValue<'ctx>,
        args_len: IntValue<'ctx>,
        env: PointerValue<'ctx>,
        env_len: IntValue<'ctx>,
        cwd: PointerValue<'ctx>,
        cwd_len: IntValue<'ctx>,
        stdin_mode: IntValue<'ctx>,
        stdout_mode: IntValue<'ctx>,
        stderr_mode: IntValue<'ctx>,
        session: IntValue<'ctx>,
        out: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty, i8_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64(), self.i8());
        let void = self.cx.void_type();
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", void.fn_type(&[ptr_ty.into()], false));
        let dup2 = libc(self.module, "dup2", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], false));
        let close = platform::close(self.cx, self.module, self.windows)?;
        let open = libc(self.module, "open", i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into()], true));
        let chdir = libc(self.module, "chdir", i32_ty.fn_type(&[ptr_ty.into()], false));
        let execvp = libc(self.module, "execvp", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let quit = libc(self.module, "_exit", void.fn_type(&[i32_ty.into()], false));
        self.mark_noreturn(quit);
        let read = platform::read(self.cx, self.module, usize_ty, self.windows)?;
        let waitpid =
            libc(self.module, "waitpid", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), i32_ty.into()], false));

        let fail = self.block(f, "spawn.fail");
        let argv_slot = self.b.build_alloca(ptr_ty, "argv.slot").map_err(llvm_err)?;
        self.b.build_store(argv_slot, ptr_ty.const_null()).map_err(llvm_err)?;
        let envp_slot = self.b.build_alloca(ptr_ty, "envp.slot").map_err(llvm_err)?;
        self.b.build_store(envp_slot, ptr_ty.const_null()).map_err(llvm_err)?;
        let cwd_slot = self.b.build_alloca(ptr_ty, "cwd.slot").map_err(llvm_err)?;
        self.b.build_store(cwd_slot, ptr_ty.const_null()).map_err(llvm_err)?;
        let fds = self.b.build_alloca(i32_ty.array_type(2), "pipe.fds").map_err(llvm_err)?;
        let err_pipe = self.b.build_alloca(i32_ty.array_type(2), "err.fds").map_err(llvm_err)?;
        let minus_one = i32_ty.const_all_ones();
        let slot_i32 = |cg: &mut Self, n: &str| -> GenResult<PointerValue<'ctx>> {
            let p = cg.b.build_alloca(i32_ty, n).map_err(llvm_err)?;
            cg.b.build_store(p, minus_one).map_err(llvm_err)?;
            Ok(p)
        };
        let in_read = slot_i32(self, "in.read")?;
        let in_write = slot_i32(self, "in.write")?;
        let out_read = slot_i32(self, "out.read")?;
        let out_write = slot_i32(self, "out.write")?;
        let err_read = slot_i32(self, "err.read")?;
        let err_write = slot_i32(self, "err.write")?;
        let devnull = slot_i32(self, "devnull")?;
        let report_read = slot_i32(self, "report.read")?;
        let report_write = slot_i32(self, "report.write")?;
        let load_i32 = |cg: &mut Self, slot: PointerValue<'ctx>| -> GenResult<IntValue<'ctx>> {
            Ok(cg.b.build_load(i32_ty, slot, "").map_err(llvm_err)?.into_int_value())
        };
        let store_i32 = |cg: &mut Self, slot: PointerValue<'ctx>, value: IntValue<'ctx>| -> GenResult<()> {
            cg.b.build_store(slot, value).map_err(llvm_err)?;
            Ok(())
        };

        // argv: the program, the arguments, and a null terminator.
        let argc = self.b.build_int_add(args_len, usize_ty.const_int(1, false), "argc").map_err(llvm_err)?;
        let argv_words = self.b.build_int_add(argc, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let argv_bytes = self.b.build_int_mul(argv_words, usize_ty.const_int(8, false), "").map_err(llvm_err)?;
        let argv = self.call(malloc, &[argv_bytes.into()])?.expect("malloc returns a pointer").into_pointer_value();
        self.b.build_store(argv_slot, argv).map_err(llvm_err)?;
        let program_c = self.cstring_of(program, program_len, malloc)?;
        let first_slot =
            unsafe { self.b.build_in_bounds_gep(ptr_ty, argv, &[usize_ty.const_zero()], "") }.map_err(llvm_err)?;
        self.b.build_store(first_slot, program_c).map_err(llvm_err)?;
        let index = self.b.build_alloca(usize_ty, "argv.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let args_head = self.block(f, "argv.head");
        let args_body = self.block(f, "argv.body");
        let args_done = self.block(f, "argv.done");
        self.b.build_unconditional_branch(args_head).map_err(llvm_err)?;
        self.b.position_at_end(args_head);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, args_len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, args_body, args_done).map_err(llvm_err)?;
        self.b.position_at_end(args_body);
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, args, &[i], "arg.elem") }.map_err(llvm_err)?;
        let (arg_ptr, arg_len) = self.text_parts(elem)?;
        let arg_c = self.cstring_of(arg_ptr, arg_len, malloc)?;
        let next_index = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, argv, &[next_index], "") }.map_err(llvm_err)?;
        self.b.build_store(slot, arg_c).map_err(llvm_err)?;
        self.b.build_store(index, next_index).map_err(llvm_err)?;
        self.b.build_unconditional_branch(args_head).map_err(llvm_err)?;
        self.b.position_at_end(args_done);
        let end_slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, argv, &[argc], "") }.map_err(llvm_err)?;
        self.b.build_store(end_slot, ptr_ty.const_null()).map_err(llvm_err)?;

        // envp: the final environment and a null terminator.
        let envp_words = self.b.build_int_add(env_len, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let envp_bytes = self.b.build_int_mul(envp_words, usize_ty.const_int(8, false), "").map_err(llvm_err)?;
        let envp = self.call(malloc, &[envp_bytes.into()])?.expect("malloc returns a pointer").into_pointer_value();
        self.b.build_store(envp_slot, envp).map_err(llvm_err)?;
        let env_index = self.b.build_alloca(usize_ty, "envp.i").map_err(llvm_err)?;
        self.b.build_store(env_index, usize_ty.const_zero()).map_err(llvm_err)?;
        let env_head = self.block(f, "envp.head");
        let env_body = self.block(f, "envp.body");
        let env_done = self.block(f, "envp.done");
        self.b.build_unconditional_branch(env_head).map_err(llvm_err)?;
        self.b.position_at_end(env_head);
        let i = self.b.build_load(usize_ty, env_index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, env_len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, env_body, env_done).map_err(llvm_err)?;
        self.b.position_at_end(env_body);
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, env, &[i], "env.elem") }.map_err(llvm_err)?;
        let (env_ptr, entry_len) = self.text_parts(elem)?;
        let entry_c = self.cstring_of(env_ptr, entry_len, malloc)?;
        let slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, envp, &[i], "") }.map_err(llvm_err)?;
        self.b.build_store(slot, entry_c).map_err(llvm_err)?;
        let next_index = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(env_index, next_index).map_err(llvm_err)?;
        self.b.build_unconditional_branch(env_head).map_err(llvm_err)?;
        self.b.position_at_end(env_done);
        let end_slot = unsafe { self.b.build_in_bounds_gep(ptr_ty, envp, &[env_len], "") }.map_err(llvm_err)?;
        self.b.build_store(end_slot, ptr_ty.const_null()).map_err(llvm_err)?;
        let cwd_c = self.cstring_of(cwd, cwd_len, malloc)?;
        self.b.build_store(cwd_slot, cwd_c).map_err(llvm_err)?;

        // The error pipe reports a failed `exec`; it closes itself on a successful one.
        let r = self.call(pipe, &[err_pipe.into()])?.expect("pipe returns a status").into_int_value();
        let failed_pipe = self.truthy(r)?;
        let have_report = self.block(f, "report.have");
        self.b.build_conditional_branch(failed_pipe, fail, have_report).map_err(llvm_err)?;
        self.b.position_at_end(have_report);
        let fds_ptr = |cg: &mut Self, at: u64| -> GenResult<PointerValue<'ctx>> {
            unsafe { cg.b.build_in_bounds_gep(i32_ty, err_pipe, &[usize_ty.const_int(at, false)], "") }
                .map_err(llvm_err)
        };
        let p0 = fds_ptr(self, 0)?;
        let p1 = fds_ptr(self, 1)?;
        let rfd = self.b.build_load(i32_ty, p0, "").map_err(llvm_err)?.into_int_value();
        let wfd = self.b.build_load(i32_ty, p1, "").map_err(llvm_err)?.into_int_value();
        store_i32(self, report_read, rfd)?;
        store_i32(self, report_write, wfd)?;

        // The standard streams.
        let pipe_slot = |cg: &mut Self, at: u64| -> GenResult<PointerValue<'ctx>> {
            unsafe { cg.b.build_in_bounds_gep(i32_ty, fds, &[usize_ty.const_int(at, false)], "") }.map_err(llvm_err)
        };
        // stdin
        let in_pipe = self.block(f, "stdin.pipe");
        let after_in = self.block(f, "stdin.after");
        let want =
            self.b.build_int_compare(IntPredicate::EQ, stdin_mode, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(want, in_pipe, after_in).map_err(llvm_err)?;
        self.b.position_at_end(in_pipe);
        let r = self.call(pipe, &[fds.into()])?.expect("pipe returns a status").into_int_value();
        let bad_pipe = self.truthy(r)?;
        let in_ok = self.block(f, "stdin.ok");
        self.b.build_conditional_branch(bad_pipe, fail, in_ok).map_err(llvm_err)?;
        self.b.position_at_end(in_ok);
        let p0 = pipe_slot(self, 0)?;
        let p1 = pipe_slot(self, 1)?;
        store_i32(self, in_read, self.b.build_load(i32_ty, p0, "").map_err(llvm_err)?.into_int_value())?;
        store_i32(self, in_write, self.b.build_load(i32_ty, p1, "").map_err(llvm_err)?.into_int_value())?;
        self.b.build_unconditional_branch(after_in).map_err(llvm_err)?;
        self.b.position_at_end(after_in);
        // stdout
        let out_pipe = self.block(f, "stdout.pipe");
        let after_out = self.block(f, "stdout.after");
        let want = self
            .b
            .build_int_compare(IntPredicate::EQ, stdout_mode, i32_ty.const_int(1, false), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(want, out_pipe, after_out).map_err(llvm_err)?;
        self.b.position_at_end(out_pipe);
        let r = self.call(pipe, &[fds.into()])?.expect("pipe returns a status").into_int_value();
        let bad_pipe = self.truthy(r)?;
        let out_ok = self.block(f, "stdout.ok");
        self.b.build_conditional_branch(bad_pipe, fail, out_ok).map_err(llvm_err)?;
        self.b.position_at_end(out_ok);
        let p0 = pipe_slot(self, 0)?;
        let p1 = pipe_slot(self, 1)?;
        store_i32(self, out_read, self.b.build_load(i32_ty, p0, "").map_err(llvm_err)?.into_int_value())?;
        store_i32(self, out_write, self.b.build_load(i32_ty, p1, "").map_err(llvm_err)?.into_int_value())?;
        self.b.build_unconditional_branch(after_out).map_err(llvm_err)?;
        self.b.position_at_end(after_out);
        // stderr
        let err_pipe_bb = self.block(f, "stderr.pipe");
        let after_err = self.block(f, "stderr.after");
        let want = self
            .b
            .build_int_compare(IntPredicate::EQ, stderr_mode, i32_ty.const_int(1, false), "")
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(want, err_pipe_bb, after_err).map_err(llvm_err)?;
        self.b.position_at_end(err_pipe_bb);
        let r = self.call(pipe, &[fds.into()])?.expect("pipe returns a status").into_int_value();
        let bad_pipe = self.truthy(r)?;
        let err_ok = self.block(f, "stderr.ok");
        self.b.build_conditional_branch(bad_pipe, fail, err_ok).map_err(llvm_err)?;
        self.b.position_at_end(err_ok);
        let p0 = pipe_slot(self, 0)?;
        let p1 = pipe_slot(self, 1)?;
        store_i32(self, err_read, self.b.build_load(i32_ty, p0, "").map_err(llvm_err)?.into_int_value())?;
        store_i32(self, err_write, self.b.build_load(i32_ty, p1, "").map_err(llvm_err)?.into_int_value())?;
        self.b.build_unconditional_branch(after_err).map_err(llvm_err)?;
        self.b.position_at_end(after_err);
        // /dev/null for a null stream.
        let null_bb = self.block(f, "null.open");
        let after_null = self.block(f, "null.after");
        let wants_null = self
            .b
            .build_or(
                self.b
                    .build_or(
                        self.b
                            .build_int_compare(IntPredicate::EQ, stdin_mode, i32_ty.const_int(2, false), "")
                            .map_err(llvm_err)?,
                        self.b
                            .build_int_compare(IntPredicate::EQ, stdout_mode, i32_ty.const_int(2, false), "")
                            .map_err(llvm_err)?,
                        "",
                    )
                    .map_err(llvm_err)?,
                self.b
                    .build_int_compare(IntPredicate::EQ, stderr_mode, i32_ty.const_int(2, false), "")
                    .map_err(llvm_err)?,
                "",
            )
            .map_err(llvm_err)?;
        self.b.build_conditional_branch(wants_null, null_bb, after_null).map_err(llvm_err)?;
        self.b.position_at_end(null_bb);
        let devnull_path = self.bytes(b"/dev/null\0");
        let flags = i32_ty.const_int(2 | if self.darwin { 0x1000000 } else { 0x80000 }, false);
        let r = self
            .call(open, &[devnull_path.into(), flags.into(), i32_ty.const_zero().into()])?
            .expect("open returns a descriptor")
            .into_int_value();
        let bad_open = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let opened = self.block(f, "null.opened");
        self.b.build_conditional_branch(bad_open, fail, opened).map_err(llvm_err)?;
        self.b.position_at_end(opened);
        store_i32(self, devnull, r)?;
        self.b.build_unconditional_branch(after_null).map_err(llvm_err)?;
        self.b.position_at_end(after_null);

        // Fork, and let the child become the program.
        let child = self.block(f, "fork.child");
        let parent = self.block(f, "fork.parent");
        let pid = self.call(fork, &[])?.expect("fork returns a pid").into_int_value();
        let negative = self.b.build_int_compare(IntPredicate::SLT, pid, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let zero = self.b.build_int_compare(IntPredicate::EQ, pid, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let forked = self.block(f, "fork.ok");
        self.b.build_conditional_branch(negative, fail, forked).map_err(llvm_err)?;
        self.b.position_at_end(forked);
        self.b.build_conditional_branch(zero, child, parent).map_err(llvm_err)?;

        // The richer launcher requests a separate session, with an optional controlling terminal.
        self.b.position_at_end(child);
        let report = self.block(f, "child.report");
        let setup_session = self.block(f, "child.session");
        let setup_terminal = self.block(f, "child.terminal");
        let streams = self.block(f, "child.streams");
        let separate = self.truthy(session)?;
        self.b.build_conditional_branch(separate, setup_session, streams).map_err(llvm_err)?;
        self.b.position_at_end(setup_session);
        let setsid = libc(self.module, "setsid", i32_ty.fn_type(&[], false));
        let rc = self.call(setsid, &[])?.expect("setsid returns a session ID").into_int_value();
        let bad = self.b.build_int_compare(IntPredicate::SLT, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let session_done = self.block(f, "child.session.done");
        self.b.build_conditional_branch(bad, report, session_done).map_err(llvm_err)?;
        self.b.position_at_end(session_done);
        let tty =
            self.b.build_int_compare(IntPredicate::EQ, session, i32_ty.const_int(2, false), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(tty, setup_terminal, streams).map_err(llvm_err)?;
        self.b.position_at_end(setup_terminal);
        let ioctl = libc(self.module, "ioctl", i32_ty.fn_type(&[i32_ty.into(), usize_ty.into()], true));
        let request = if self.darwin { 0x2000_7461 } else { 0x540e };
        let fd = self.b.build_int_sub(stdin_mode, i32_ty.const_int(3, false), "").map_err(llvm_err)?;
        let rc = self
            .call(ioctl, &[fd.into(), usize_ty.const_int(request, false).into(), i32_ty.const_zero().into()])?
            .expect("ioctl returns a status")
            .into_int_value();
        let bad = self.truthy(rc)?;
        self.b.build_conditional_branch(bad, report, streams).map_err(llvm_err)?;
        self.b.position_at_end(streams);
        let rfd = load_i32(self, report_read)?;
        self.call(close, &[rfd.into()])?;
        let dup_stream = |cg: &mut Self,
                          mode: IntValue<'ctx>,
                          child_end: PointerValue<'ctx>,
                          target: u64,
                          devnull: PointerValue<'ctx>|
         -> GenResult<()> {
            let pipe_bb = cg.block(f, "child.pipe");
            let null_bb = cg.block(f, "child.null");
            let done = cg.block(f, "child.done");
            let explicit = cg.block(f, "child.explicit");
            let low_mode = cg.block(f, "child.default");
            let has_fd =
                cg.b.build_int_compare(IntPredicate::SGE, mode, i32_ty.const_int(3, false), "").map_err(llvm_err)?;
            cg.b.build_conditional_branch(has_fd, explicit, low_mode).map_err(llvm_err)?;
            cg.b.position_at_end(explicit);
            let fd = cg.b.build_int_sub(mode, i32_ty.const_int(3, false), "").map_err(llvm_err)?;
            let rc = cg
                .call(dup2, &[fd.into(), i32_ty.const_int(target, false).into()])?
                .expect("dup2 returns a descriptor")
                .into_int_value();
            let bad = cg.b.build_int_compare(IntPredicate::SLT, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
            cg.b.build_conditional_branch(bad, report, done).map_err(llvm_err)?;
            cg.b.position_at_end(low_mode);
            let is_pipe =
                cg.b.build_int_compare(IntPredicate::EQ, mode, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
            cg.b.build_conditional_branch(is_pipe, pipe_bb, null_bb).map_err(llvm_err)?;
            cg.b.position_at_end(pipe_bb);
            let fd = load_i32(cg, child_end)?;
            cg.call(dup2, &[fd.into(), i32_ty.const_int(target, false).into()])?;
            cg.b.build_unconditional_branch(done).map_err(llvm_err)?;
            cg.b.position_at_end(null_bb);
            let is_null =
                cg.b.build_int_compare(IntPredicate::EQ, mode, i32_ty.const_int(2, false), "").map_err(llvm_err)?;
            let open_null = cg.block(f, "child.open.null");
            cg.b.build_conditional_branch(is_null, open_null, done).map_err(llvm_err)?;
            cg.b.position_at_end(open_null);
            let fd = load_i32(cg, devnull)?;
            cg.call(dup2, &[fd.into(), i32_ty.const_int(target, false).into()])?;
            cg.b.build_unconditional_branch(done).map_err(llvm_err)?;
            cg.b.position_at_end(done);
            Ok(())
        };
        dup_stream(self, stdin_mode, in_read, 0, devnull)?;
        dup_stream(self, stdout_mode, out_write, 1, devnull)?;
        dup_stream(self, stderr_mode, err_write, 2, devnull)?;
        let child_fd = |cg: &mut Self, slot: PointerValue<'ctx>| -> GenResult<()> {
            let fd = load_i32(cg, slot)?;
            cg.call(close, &[fd.into()])?;
            Ok(())
        };
        child_fd(self, in_read)?;
        child_fd(self, in_write)?;
        child_fd(self, out_read)?;
        child_fd(self, out_write)?;
        child_fd(self, err_read)?;
        child_fd(self, err_write)?;
        child_fd(self, devnull)?;
        let has_cwd =
            self.b.build_int_compare(IntPredicate::NE, cwd_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let chdir_bb = self.block(f, "child.chdir");
        let after_chdir = self.block(f, "child.chdir.after");
        self.b.build_conditional_branch(has_cwd, chdir_bb, after_chdir).map_err(llvm_err)?;
        self.b.position_at_end(chdir_bb);
        let cwd_c = self.b.build_load(ptr_ty, cwd_slot, "").map_err(llvm_err)?.into_pointer_value();
        let r = self.call(chdir, &[cwd_c.into()])?.expect("chdir returns a status").into_int_value();
        let bad_chdir = self.b.build_int_compare(IntPredicate::NE, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(bad_chdir, report, after_chdir).map_err(llvm_err)?;
        self.b.position_at_end(after_chdir);
        // `execvp` reads `environ`, so the child's environment becomes the one the command searches and runs in.
        let environ = self.environ_global();
        let envp = self.b.build_load(ptr_ty, envp_slot, "").map_err(llvm_err)?.into_pointer_value();
        self.b.build_store(environ, envp).map_err(llvm_err)?;
        let argv = self.b.build_load(ptr_ty, argv_slot, "").map_err(llvm_err)?.into_pointer_value();
        let program_c = self.b.build_load(ptr_ty, argv, "").map_err(llvm_err)?.into_pointer_value();
        self.call(execvp, &[program_c.into(), argv.into()])?;
        self.b.build_unconditional_branch(report).map_err(llvm_err)?;
        self.b.position_at_end(report);
        let one = self.b.build_alloca(i8_ty, "one").map_err(llvm_err)?;
        self.b.build_store(one, i8_ty.const_int(1, false)).map_err(llvm_err)?;
        let wfd = load_i32(self, report_write)?;
        let write = platform::write(self.cx, self.module, usize_ty, self.windows)?;
        self.call(write, &[wfd.into(), one.into(), usize_ty.const_int(1, false).into()])?;
        self.call(quit, &[i32_ty.const_int(127, false).into()])?;
        self.b.build_unreachable().map_err(llvm_err)?;

        // Parent.
        self.b.position_at_end(parent);
        let wfd = load_i32(self, report_write)?;
        self.call(close, &[wfd.into()])?;
        for slot in [in_read, out_write, err_write, devnull] {
            let fd = load_i32(self, slot)?;
            self.call(close, &[fd.into()])?;
        }
        let byte = self.b.build_alloca(i8_ty, "report.byte").map_err(llvm_err)?;
        let rfd = load_i32(self, report_read)?;
        let n = self
            .call(read, &[rfd.into(), byte.into(), usize_ty.const_int(1, false).into()])?
            .expect("read returns a count")
            .into_int_value();
        let positive = self.b.build_int_compare(IntPredicate::SGT, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let exec_failed = self.block(f, "exec.failed");
        let exec_ok = self.block(f, "exec.ok");
        self.b.build_conditional_branch(positive, exec_failed, exec_ok).map_err(llvm_err)?;
        self.b.position_at_end(exec_failed);
        let rfd = load_i32(self, report_read)?;
        self.call(close, &[rfd.into()])?;
        for slot in [in_write, out_read, err_read] {
            let fd = load_i32(self, slot)?;
            self.call(close, &[fd.into()])?;
        }
        let status = self.b.build_alloca(i32_ty, "reap.status").map_err(llvm_err)?;
        self.call(waitpid, &[pid.into(), status.into(), i32_ty.const_zero().into()])?;
        self.free_cstring_array_if_present(f, argv_slot, argc, free)?;
        self.free_cstring_array_if_present(f, envp_slot, env_len, free)?;
        let cwd_c = self.b.build_load(ptr_ty, cwd_slot, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[cwd_c.into()])?;
        self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;

        self.b.position_at_end(exec_ok);
        let rfd = load_i32(self, report_read)?;
        self.call(close, &[rfd.into()])?;
        self.free_cstring_array_if_present(f, argv_slot, argc, free)?;
        self.free_cstring_array_if_present(f, envp_slot, env_len, free)?;
        let cwd_c = self.b.build_load(ptr_ty, cwd_slot, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[cwd_c.into()])?;
        let set_out = |cg: &mut Self, at: u64, value: IntValue<'ctx>| -> GenResult<()> {
            let slot = unsafe { cg.b.build_in_bounds_gep(i64_ty, out, &[usize_ty.const_int(at, false)], "spawn.out") }
                .map_err(llvm_err)?;
            let value = cg.b.build_int_z_extend(value, i64_ty, "").map_err(llvm_err)?;
            cg.b.build_store(slot, value).map_err(llvm_err)?;
            Ok(())
        };
        set_out(self, 0, pid)?;
        let zero64 = i64_ty.const_zero();
        let slot = unsafe { self.b.build_in_bounds_gep(i64_ty, out, &[usize_ty.const_int(1, false)], "") }
            .map_err(llvm_err)?;
        self.b.build_store(slot, zero64).map_err(llvm_err)?;
        for (at, mode, fd_slot) in
            [(2u64, stdin_mode, in_write), (3, stdout_mode, out_read), (4, stderr_mode, err_read)]
        {
            let piped =
                self.b.build_int_compare(IntPredicate::EQ, mode, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
            let fd = load_i32(self, fd_slot)?;
            let fd64 = self.b.build_int_z_extend(fd, i64_ty, "").map_err(llvm_err)?;
            let value = self.b.build_select(piped, fd64, i64_ty.const_zero(), "").map_err(llvm_err)?.into_int_value();
            let slot = unsafe { self.b.build_in_bounds_gep(i64_ty, out, &[usize_ty.const_int(at, false)], "") }
                .map_err(llvm_err)?;
            self.b.build_store(slot, value).map_err(llvm_err)?;
        }
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

        // Failure before the child exists: close whatever was opened and release what was allocated.
        self.b.position_at_end(fail);
        for slot in [in_read, in_write, out_read, out_write, err_read, err_write, devnull, report_read, report_write] {
            let fd = load_i32(self, slot)?;
            self.call(close, &[fd.into()])?;
        }
        self.free_cstring_array_if_present(f, argv_slot, argc, free)?;
        self.free_cstring_array_if_present(f, envp_slot, env_len, free)?;
        let cwd_c = self.b.build_load(ptr_ty, cwd_slot, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[cwd_c.into()])?;
        self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(())
    }

    /// A private NUL-terminated UTF-16 constant.
    fn wide_literal(&mut self, text: &str) -> PointerValue<'ctx> {
        let values: Vec<inkwell::values::IntValue<'ctx>> = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .map(|u| self.cx.i16_type().const_int(u64::from(u), false))
            .collect();
        let data = self.cx.i16_type().const_array(&values);
        let global = self.module.add_global(data.get_type(), None, &format!("rt.wide.{}", self.globals));
        self.globals += 1;
        global.set_initializer(&data);
        global.set_constant(true);
        global.set_linkage(Linkage::Private);
        global.set_unnamed_addr(true);
        global.as_pointer_value()
    }

    /// One inheritable pipe: returns `(child handle, parent CRT descriptor)`. The descriptor is -1 and the handle 0
    /// when the pipe could not be created.
    fn windows_pipe(&mut self, sa: PointerValue<'ctx>, stdin: bool) -> GenResult<(IntValue<'ctx>, IntValue<'ctx>)> {
        let (i32_ty, i64_ty, ptr_ty) = (self.i32(), self.i64(), self.ptr_ty);
        let create_pipe = libc(
            self.module,
            "CreatePipe",
            i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), ptr_ty.into(), i32_ty.into()], false),
        );
        let set_handle = libc(
            self.module,
            "SetHandleInformation",
            i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), i32_ty.into()], false),
        );
        let open_os = libc(self.module, "_open_osfhandle", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let close_handle = libc(self.module, "CloseHandle", i32_ty.fn_type(&[i64_ty.into()], false));
        let f = self.b.get_insert_block().and_then(|b| b.get_parent()).expect("positioned");
        let read = self.b.build_alloca(i64_ty, "pipe.read").map_err(llvm_err)?;
        let write = self.b.build_alloca(i64_ty, "pipe.write").map_err(llvm_err)?;
        self.b.build_store(read, i64_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_store(write, i64_ty.const_zero()).map_err(llvm_err)?;
        let child = self.b.build_alloca(i64_ty, "pipe.child").map_err(llvm_err)?;
        self.b.build_store(child, i64_ty.const_zero()).map_err(llvm_err)?;
        let fd = self.b.build_alloca(i32_ty, "pipe.fd").map_err(llvm_err)?;
        self.b.build_store(fd, i32_ty.const_all_ones()).map_err(llvm_err)?;
        let ok = self
            .call(create_pipe, &[read.into(), write.into(), sa.into(), i32_ty.const_zero().into()])?
            .expect("CreatePipe returns a flag")
            .into_int_value();
        let ok = self.truthy(ok)?;
        let good = self.block(f, "pipe.good");
        let done = self.block(f, "pipe.done");
        self.b.build_conditional_branch(ok, good, done).map_err(llvm_err)?;
        self.b.position_at_end(good);
        let read_h = self.b.build_load(i64_ty, read, "").map_err(llvm_err)?.into_int_value();
        let write_h = self.b.build_load(i64_ty, write, "").map_err(llvm_err)?.into_int_value();
        let (child_h, parent_h) = if stdin { (read_h, write_h) } else { (write_h, read_h) };
        self.b.build_store(child, child_h).map_err(llvm_err)?;
        // The parent's end must not leak into the child.
        let set = self
            .call(set_handle, &[parent_h.into(), i32_ty.const_int(1, false).into(), i32_ty.const_zero().into()])?
            .expect("SetHandleInformation returns a flag")
            .into_int_value();
        let set = self.truthy(set)?;
        let opened = self.block(f, "pipe.opened");
        let cleanup = self.block(f, "pipe.cleanup");
        self.b.build_conditional_branch(set, opened, cleanup).map_err(llvm_err)?;
        self.b.position_at_end(opened);
        let handle_fd = self
            .call(open_os, &[parent_h.into(), i32_ty.const_int(0x8000, false).into()])?
            .expect("_open_osfhandle returns a descriptor")
            .into_int_value();
        let invalid =
            self.b.build_int_compare(IntPredicate::EQ, handle_fd, i32_ty.const_all_ones(), "").map_err(llvm_err)?;
        let keep = self.block(f, "pipe.keep");
        let drop_handle = self.block(f, "pipe.drop");
        self.b.build_conditional_branch(invalid, drop_handle, keep).map_err(llvm_err)?;
        self.b.position_at_end(keep);
        self.b.build_store(fd, handle_fd).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(drop_handle);
        self.call(close_handle, &[parent_h.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(cleanup);
        self.call(close_handle, &[parent_h.into()])?;
        self.call(close_handle, &[child_h.into()])?;
        self.b.build_store(child, i64_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        let child = self.b.build_load(i64_ty, child, "child").map_err(llvm_err)?.into_int_value();
        let fd = self.b.build_load(i32_ty, fd, "fd").map_err(llvm_err)?.into_int_value();
        Ok((child, fd))
    }

    /// Opens `NUL` as an inheritable handle, or returns 0.
    fn windows_nul_handle(&mut self, sa: PointerValue<'ctx>, path: PointerValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let create_file = libc(
            self.module,
            "CreateFileW",
            i64_ty.fn_type(
                &[
                    self.ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    self.ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    i64_ty.into(),
                ],
                false,
            ),
        );
        let handle = self
            .call(
                create_file,
                &[
                    path.into(),
                    i32_ty.const_int(0xC000_0000, false).into(),
                    i32_ty.const_int(3, false).into(),
                    sa.into(),
                    i32_ty.const_int(3, false).into(),
                    i32_ty.const_zero().into(),
                    i64_ty.const_zero().into(),
                ],
            )?
            .expect("CreateFileW returns a handle")
            .into_int_value();
        let invalid =
            self.b.build_int_compare(IntPredicate::EQ, handle, i64_ty.const_all_ones(), "").map_err(llvm_err)?;
        Ok(self.b.build_select(invalid, i64_ty.const_zero(), handle, "").map_err(llvm_err)?.into_int_value())
    }

    /// A duplicate of one of the parent's standard handles, made inheritable; 0 when it cannot be duplicated.
    fn windows_dup_std(&mut self, which: i32) -> GenResult<IntValue<'ctx>> {
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let get = libc(self.module, "GetStdHandle", i64_ty.fn_type(&[i32_ty.into()], false));
        let dup = libc(
            self.module,
            "DuplicateHandle",
            i32_ty.fn_type(
                &[
                    i64_ty.into(),
                    i64_ty.into(),
                    i64_ty.into(),
                    self.ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                ],
                false,
            ),
        );
        let handle = self
            .call(get, &[i32_ty.const_int(u64::from(which as u32), false).into()])?
            .expect("GetStdHandle returns a handle")
            .into_int_value();
        let target = self.b.build_alloca(i64_ty, "dup.handle").map_err(llvm_err)?;
        self.b.build_store(target, i64_ty.const_zero()).map_err(llvm_err)?;
        let current = i64_ty.const_all_ones();
        let ok = self
            .call(
                dup,
                &[
                    current.into(),
                    handle.into(),
                    current.into(),
                    target.into(),
                    i32_ty.const_zero().into(),
                    i32_ty.const_int(1, false).into(),
                    i32_ty.const_int(2, false).into(),
                ],
            )?
            .expect("DuplicateHandle returns a flag")
            .into_int_value();
        let ok = self.truthy(ok)?;
        let got = self.b.build_load(i64_ty, target, "").map_err(llvm_err)?.into_int_value();
        Ok(self.b.build_select(ok, got, i64_ty.const_zero(), "").map_err(llvm_err)?.into_int_value())
    }

    /// Connects one standard stream for `CreateProcessW`: a pipe, `NUL`, or a duplicate of the parent's handle.
    #[allow(clippy::too_many_arguments)]
    fn windows_pick_stream(
        &mut self,
        f: FunctionValue<'ctx>,
        mode: IntValue<'ctx>,
        stdin: bool,
        std_index: i32,
        sa: PointerValue<'ctx>,
        nul: PointerValue<'ctx>,
        fd_slot: PointerValue<'ctx>,
        child_slot: PointerValue<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> GenResult<()> {
        let (i32_ty, i64_ty) = (self.i32(), self.i64());
        let pipe_bb = self.block(f, "stream.pipe");
        let nul_bb = self.block(f, "stream.nul");
        let inherit_bb = self.block(f, "stream.inherit");
        let done = self.block(f, "stream.done");
        let is_pipe =
            self.b.build_int_compare(IntPredicate::EQ, mode, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let is_nul =
            self.b.build_int_compare(IntPredicate::EQ, mode, i32_ty.const_int(2, false), "").map_err(llvm_err)?;
        let not_pipe = self.block(f, "stream.not.pipe");
        self.b.build_conditional_branch(is_pipe, pipe_bb, not_pipe).map_err(llvm_err)?;
        self.b.position_at_end(not_pipe);
        self.b.build_conditional_branch(is_nul, nul_bb, inherit_bb).map_err(llvm_err)?;

        self.b.position_at_end(pipe_bb);
        let (child, fd) = self.windows_pipe(sa, stdin)?;
        let good = self
            .b
            .build_and(
                self.b.build_int_compare(IntPredicate::NE, child, i64_ty.const_zero(), "").map_err(llvm_err)?,
                self.b.build_int_compare(IntPredicate::NE, fd, i32_ty.const_all_ones(), "").map_err(llvm_err)?,
                "",
            )
            .map_err(llvm_err)?;
        let store = self.block(f, "stream.pipe.store");
        self.b.build_conditional_branch(good, store, fail).map_err(llvm_err)?;
        self.b.position_at_end(store);
        self.b.build_store(fd_slot, fd).map_err(llvm_err)?;
        self.b.build_store(child_slot, child).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(nul_bb);
        let child = self.windows_nul_handle(sa, nul)?;
        let good = self.b.build_int_compare(IntPredicate::NE, child, i64_ty.const_zero(), "").map_err(llvm_err)?;
        let store = self.block(f, "stream.nul.store");
        self.b.build_conditional_branch(good, store, fail).map_err(llvm_err)?;
        self.b.position_at_end(store);
        self.b.build_store(child_slot, child).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;

        self.b.position_at_end(inherit_bb);
        let child = self.windows_dup_std(std_index)?;
        let good = self.b.build_int_compare(IntPredicate::NE, child, i64_ty.const_zero(), "").map_err(llvm_err)?;
        let store = self.block(f, "stream.inherit.store");
        self.b.build_conditional_branch(good, store, fail).map_err(llvm_err)?;
        self.b.position_at_end(store);
        self.b.build_store(child_slot, child).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        Ok(())
    }

    /// Creates a STARTUPINFOEX handle allowlist for a legacy Command's three standard streams.
    /// The caller keeps the handle array alive until the list is deleted.
    fn windows_stream_attributes(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let init = libc(
            self.module,
            "InitializeProcThreadAttributeList",
            i32_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into()], false),
        );
        let update = libc(
            self.module,
            "UpdateProcThreadAttribute",
            i32_ty.fn_type(
                &[
                    ptr_ty.into(),
                    i32_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    usize_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                ],
                false,
            ),
        );
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let f = self.function("carrot_rt_windows_stream_attributes", ptr_ty.fn_type(&[ptr_ty.into()], false));
        let handles = Self::ptr_param(f, 0);
        let size = self.b.build_alloca(usize_ty, "attributes.size").map_err(llvm_err)?;
        self.b.build_store(size, usize_ty.const_zero()).map_err(llvm_err)?;
        let one = i32_ty.const_int(1, false);
        let zero = i32_ty.const_zero();
        let null = ptr_ty.const_null();
        self.call(init, &[null.into(), one.into(), zero.into(), size.into()])?;
        let amount = self.b.build_load(usize_ty, size, "").map_err(llvm_err)?;
        let mem = self.call(malloc, &[amount.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let allocation_failed = self.b.build_is_null(mem, "").map_err(llvm_err)?;
        let allocated = self.block(f, "attributes.allocated");
        let bad = self.block(f, "attributes.bad");
        self.b.build_conditional_branch(allocation_failed, bad, allocated).map_err(llvm_err)?;
        self.b.position_at_end(allocated);
        let ok = self
            .call(init, &[mem.into(), one.into(), zero.into(), size.into()])?
            .expect("InitializeProcThreadAttributeList returns a flag")
            .into_int_value();
        let initialized = self.block(f, "attributes.initialized");
        let uninitialized = self.block(f, "attributes.uninitialized");
        self.b.build_conditional_branch(self.truthy(ok)?, initialized, uninitialized).map_err(llvm_err)?;
        self.b.position_at_end(initialized);
        let ok = self
            .call(
                update,
                &[
                    mem.into(),
                    zero.into(),
                    usize_ty.const_int(0x20002, false).into(),
                    handles.into(),
                    usize_ty.const_int(24, false).into(),
                    null.into(),
                    null.into(),
                ],
            )?
            .expect("UpdateProcThreadAttribute returns a flag")
            .into_int_value();
        let ready = self.block(f, "attributes.ready");
        let cleanup = self.block(f, "attributes.cleanup");
        self.b.build_conditional_branch(self.truthy(ok)?, ready, cleanup).map_err(llvm_err)?;
        self.b.position_at_end(ready);
        self.b.build_return(Some(&mem)).map_err(llvm_err)?;
        self.b.position_at_end(cleanup);
        self.delete_windows_stream_attributes(mem)?;
        self.b.build_unconditional_branch(bad).map_err(llvm_err)?;
        self.b.position_at_end(uninitialized);
        self.call(free, &[mem.into()])?;
        self.b.build_unconditional_branch(bad).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        self.b.build_return(Some(&null)).map_err(llvm_err)?;
        Ok(f)
    }

    fn delete_windows_stream_attributes(&mut self, list: PointerValue<'ctx>) -> GenResult<()> {
        let signature = self.cx.void_type().fn_type(&[self.ptr_ty.into()], false);
        let delete = libc(self.module, "DeleteProcThreadAttributeList", signature);
        let free = libc(self.module, "free", signature);
        self.call(delete, &[list.into()])?;
        self.call(free, &[list.into()])?;
        Ok(())
    }

    /// `process_spawn` on Windows: `CreateProcessW` with a final environment block and inheritable pipes.
    #[allow(clippy::too_many_arguments)]
    fn process_spawn_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        _program: PointerValue<'ctx>,
        _program_len: IntValue<'ctx>,
        _args: PointerValue<'ctx>,
        _args_len: IntValue<'ctx>,
        env: PointerValue<'ctx>,
        env_len: IntValue<'ctx>,
        cwd: PointerValue<'ctx>,
        cwd_len: IntValue<'ctx>,
        cmdline: PointerValue<'ctx>,
        cmdline_len: IntValue<'ctx>,
        stdin_mode: IntValue<'ctx>,
        stdout_mode: IntValue<'ctx>,
        stderr_mode: IntValue<'ctx>,
        session: IntValue<'ctx>,
        startup: IntValue<'ctx>,
        startup_inherit: IntValue<'ctx>,
        out: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (usize_ty, ptr_ty, i32_ty, i64_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i64());
        let void = self.cx.void_type();
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", void.fn_type(&[ptr_ty.into()], false));
        let memset =
            libc(self.module, "memset", ptr_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), usize_ty.into()], false));
        let create = libc(
            self.module,
            "CreateProcessW",
            i32_ty.fn_type(
                &[
                    ptr_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                    i32_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                ],
                false,
            ),
        );
        let close_handle = libc(self.module, "CloseHandle", i32_ty.fn_type(&[i64_ty.into()], false));
        let close_fd = platform::close(self.cx, self.module, self.windows)?;
        let start = self.b.get_insert_block().expect("the launcher is positioned");
        let make_stream_attributes = self.windows_stream_attributes()?;
        self.b.position_at_end(start);

        let fail = self.block(f, "spawn.fail");
        let fail_free = self.block(f, "spawn.fail.free");
        let env_block = self.b.build_alloca(ptr_ty, "env.block").map_err(llvm_err)?;
        self.b.build_store(env_block, ptr_ty.const_null()).map_err(llvm_err)?;
        let cmdline_wide = self.b.build_alloca(ptr_ty, "cmdline.wide").map_err(llvm_err)?;
        self.b.build_store(cmdline_wide, ptr_ty.const_null()).map_err(llvm_err)?;
        let cwd_wide = self.b.build_alloca(ptr_ty, "cwd.wide").map_err(llvm_err)?;
        self.b.build_store(cwd_wide, ptr_ty.const_null()).map_err(llvm_err)?;
        // The Windows structures and the stream bookkeeping live in the entry block, so every failure path can
        // release them.
        let sa = self.b.build_alloca(i64_ty.array_type(3), "sa").map_err(llvm_err)?;
        self.call(memset, &[sa.into(), i32_ty.const_zero().into(), usize_ty.const_int(24, false).into()])?;
        let at = self.offset(sa, usize_ty.const_zero())?;
        self.b.build_store(at, i32_ty.const_int(24, false)).map_err(llvm_err)?;
        let at = self.offset(sa, usize_ty.const_int(16, false))?;
        self.b.build_store(at, i32_ty.const_int(1, false)).map_err(llvm_err)?;
        let si = self.b.build_alloca(i64_ty.array_type(14), "startup").map_err(llvm_err)?;
        self.call(memset, &[si.into(), i32_ty.const_zero().into(), usize_ty.const_int(112, false).into()])?;
        let streams_list = self.b.build_alloca(ptr_ty, "streams.attributes").map_err(llvm_err)?;
        self.b.build_store(streams_list, ptr_ty.const_null()).map_err(llvm_err)?;
        let at = self.offset(si, usize_ty.const_zero())?;
        self.b.build_store(at, i32_ty.const_int(104, false)).map_err(llvm_err)?;
        let pi = self.b.build_alloca(i64_ty.array_type(3), "process.info").map_err(llvm_err)?;
        self.call(memset, &[pi.into(), i32_ty.const_zero().into(), usize_ty.const_int(24, false).into()])?;
        let fds = self.b.build_alloca(i32_ty.array_type(3), "std.fds").map_err(llvm_err)?;
        let child_handles = self.b.build_alloca(i64_ty.array_type(3), "std.handles").map_err(llvm_err)?;
        for i in 0..3u64 {
            let slot = unsafe { self.b.build_in_bounds_gep(i32_ty, fds, &[usize_ty.const_int(i, false)], "") }
                .map_err(llvm_err)?;
            self.b.build_store(slot, i32_ty.const_all_ones()).map_err(llvm_err)?;
            let slot =
                unsafe { self.b.build_in_bounds_gep(i64_ty, child_handles, &[usize_ty.const_int(i, false)], "") }
                    .map_err(llvm_err)?;
            self.b.build_store(slot, i64_ty.const_zero()).map_err(llvm_err)?;
        }

        // The environment block: `NAME=VALUE` strings, each followed by a NUL, and a final NUL.
        let total = self.b.build_alloca(usize_ty, "env.total").map_err(llvm_err)?;
        self.b.build_store(total, usize_ty.const_zero()).map_err(llvm_err)?;
        let index = self.b.build_alloca(usize_ty, "env.i").map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let units = self.b.build_alloca(usize_ty, "env.units").map_err(llvm_err)?;
        let pass1 = self.block(f, "env.pass1");
        let pass1_body = self.block(f, "env.pass1.body");
        let measured = self.block(f, "env.measured");
        self.b.build_unconditional_branch(pass1).map_err(llvm_err)?;
        self.b.position_at_end(pass1);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, env_len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, pass1_body, measured).map_err(llvm_err)?;
        self.b.position_at_end(pass1_body);
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, env, &[i], "env.elem") }.map_err(llvm_err)?;
        let (text, text_len) = self.text_parts(elem)?;
        let wide = self.utf8_to_wide(text, text_len, units)?;
        let null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        let measured_ok = self.block(f, "env.pass1.add");
        self.b.build_conditional_branch(null, fail, measured_ok).map_err(llvm_err)?;
        self.b.position_at_end(measured_ok);
        let count = self.b.build_load(usize_ty, units, "").map_err(llvm_err)?.into_int_value();
        let count = self.b.build_int_add(count, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let sum = self.b.build_load(usize_ty, total, "").map_err(llvm_err)?.into_int_value();
        let sum = self.b.build_int_add(sum, count, "").map_err(llvm_err)?;
        self.b.build_store(total, sum).map_err(llvm_err)?;
        self.call(free, &[wide.into()])?;
        let next = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(pass1).map_err(llvm_err)?;

        self.b.position_at_end(measured);
        let sum = self.b.build_load(usize_ty, total, "").map_err(llvm_err)?.into_int_value();
        let with_end = self.b.build_int_add(sum, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let block_units = self.max_usize(with_end, usize_ty.const_int(2, false))?;
        let block_bytes = self.b.build_int_mul(block_units, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let block = self.call(malloc, &[block_bytes.into()])?.expect("malloc returns a pointer").into_pointer_value();
        self.b.build_store(env_block, block).map_err(llvm_err)?;
        self.call(memset, &[block.into(), i32_ty.const_zero().into(), block_bytes.into()])?;
        let cursor = self.b.build_alloca(ptr_ty, "env.cursor").map_err(llvm_err)?;
        self.b.build_store(cursor, block).map_err(llvm_err)?;
        self.b.build_store(index, usize_ty.const_zero()).map_err(llvm_err)?;
        let pass2 = self.block(f, "env.pass2");
        let pass2_body = self.block(f, "env.pass2.body");
        let built = self.block(f, "env.built");
        self.b.build_unconditional_branch(pass2).map_err(llvm_err)?;
        self.b.position_at_end(pass2);
        let i = self.b.build_load(usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let in_range = self.b.build_int_compare(IntPredicate::ULT, i, env_len, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(in_range, pass2_body, built).map_err(llvm_err)?;
        self.b.position_at_end(pass2_body);
        let elem = unsafe { self.b.build_in_bounds_gep(self.string_ty, env, &[i], "env.elem") }.map_err(llvm_err)?;
        let (text, text_len) = self.text_parts(elem)?;
        let wide = self.utf8_to_wide(text, text_len, units)?;
        let null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        let copied = self.block(f, "env.pass2.copy");
        self.b.build_conditional_branch(null, fail, copied).map_err(llvm_err)?;
        self.b.position_at_end(copied);
        let count = self.b.build_load(usize_ty, units, "").map_err(llvm_err)?.into_int_value();
        let width = self.b.build_int_mul(count, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let at = self.b.build_load(ptr_ty, cursor, "").map_err(llvm_err)?.into_pointer_value();
        self.b.build_memcpy(at, 1, wide, 1, width).map_err(llvm_err)?;
        self.call(free, &[wide.into()])?;
        let count = self.b.build_int_add(count, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let step = self.b.build_int_mul(count, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let next = self.offset(at, step)?;
        self.b.build_store(cursor, next).map_err(llvm_err)?;
        let next = self.b.build_int_add(i, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(pass2).map_err(llvm_err)?;

        self.b.position_at_end(built);
        // The command line and the working directory, in UTF-16.
        let line_units = self.b.build_alloca(usize_ty, "cmdline.units").map_err(llvm_err)?;
        let line = self.utf8_to_wide(cmdline, cmdline_len, line_units)?;
        let null = self.b.build_is_null(line, "").map_err(llvm_err)?;
        let line_ok = self.block(f, "cmdline.ok");
        self.b.build_conditional_branch(null, fail, line_ok).map_err(llvm_err)?;
        self.b.position_at_end(line_ok);
        self.b.build_store(cmdline_wide, line).map_err(llvm_err)?;
        let has_cwd =
            self.b.build_int_compare(IntPredicate::NE, cwd_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let cwd_bb = self.block(f, "cwd.convert");
        let cwd_done = self.block(f, "cwd.converted");
        self.b.build_conditional_branch(has_cwd, cwd_bb, cwd_done).map_err(llvm_err)?;
        self.b.position_at_end(cwd_bb);
        let cwd_units = self.b.build_alloca(usize_ty, "cwd.units").map_err(llvm_err)?;
        let wide = self.utf8_to_wide(cwd, cwd_len, cwd_units)?;
        let null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        let cwd_ok = self.block(f, "cwd.ok");
        self.b.build_conditional_branch(null, fail, cwd_ok).map_err(llvm_err)?;
        self.b.position_at_end(cwd_ok);
        self.b.build_store(cwd_wide, wide).map_err(llvm_err)?;
        self.b.build_unconditional_branch(cwd_done).map_err(llvm_err)?;

        self.b.position_at_end(cwd_done);
        let redirect = self
            .b
            .build_or(
                self.b
                    .build_or(
                        self.b
                            .build_int_compare(IntPredicate::NE, stdin_mode, i32_ty.const_zero(), "")
                            .map_err(llvm_err)?,
                        self.b
                            .build_int_compare(IntPredicate::NE, stdout_mode, i32_ty.const_zero(), "")
                            .map_err(llvm_err)?,
                        "",
                    )
                    .map_err(llvm_err)?,
                self.b.build_int_compare(IntPredicate::NE, stderr_mode, i32_ty.const_zero(), "").map_err(llvm_err)?,
                "",
            )
            .map_err(llvm_err)?;
        let extended = self.truthy(startup)?;
        let ordinary = self.block(f, "spawn.ordinary");
        let plain = self.block(f, "spawn.plain");
        let redirected = self.block(f, "spawn.redirected");
        let launch = self.block(f, "spawn.launch");
        self.b.build_conditional_branch(extended, launch, ordinary).map_err(llvm_err)?;
        self.b.position_at_end(ordinary);
        self.b.build_conditional_branch(redirect, redirected, plain).map_err(llvm_err)?;

        self.b.position_at_end(redirected);
        let at = self.offset(si, usize_ty.const_int(60, false))?;
        self.b.build_store(at, i32_ty.const_int(0x100, false)).map_err(llvm_err)?;
        let nul = self.wide_literal("NUL");
        let fd_slot = |cg: &mut Self, i: u64| -> GenResult<PointerValue<'ctx>> {
            unsafe { cg.b.build_in_bounds_gep(i32_ty, fds, &[usize_ty.const_int(i, false)], "") }.map_err(llvm_err)
        };
        let handle_slot = |cg: &mut Self, i: u64| -> GenResult<PointerValue<'ctx>> {
            unsafe { cg.b.build_in_bounds_gep(i64_ty, child_handles, &[usize_ty.const_int(i, false)], "") }
                .map_err(llvm_err)
        };
        let fd0 = fd_slot(self, 0)?;
        let fd1 = fd_slot(self, 1)?;
        let fd2 = fd_slot(self, 2)?;
        let h0 = handle_slot(self, 0)?;
        let h1 = handle_slot(self, 1)?;
        let h2 = handle_slot(self, 2)?;
        self.windows_pick_stream(f, stdin_mode, true, -10, sa, nul, fd0, h0, fail)?;
        self.windows_pick_stream(f, stdout_mode, false, -11, sa, nul, fd1, h1, fail)?;
        self.windows_pick_stream(f, stderr_mode, false, -12, sa, nul, fd2, h2, fail)?;
        for i in 0..3u64 {
            let slot = handle_slot(self, i)?;
            let handle = self.b.build_load(i64_ty, slot, "").map_err(llvm_err)?.into_int_value();
            let at = self.offset(si, usize_ty.const_int(80 + 8 * i, false))?;
            self.b.build_store(at, handle).map_err(llvm_err)?;
        }
        let stream_attrs = self
            .call(make_stream_attributes, &[child_handles.into()])?
            .expect("the handle allowlist returns a pointer")
            .into_pointer_value();
        let attrs_failed = self.b.build_is_null(stream_attrs, "").map_err(llvm_err)?;
        let attrs_ready = self.block(f, "streams.attributes.ready");
        self.b.build_conditional_branch(attrs_failed, fail, attrs_ready).map_err(llvm_err)?;
        self.b.position_at_end(attrs_ready);
        self.b.build_store(streams_list, stream_attrs).map_err(llvm_err)?;
        self.b.build_store(si, i32_ty.const_int(112, false)).map_err(llvm_err)?;
        let attr_slot = self.offset(si, usize_ty.const_int(104, false))?;
        self.b.build_store(attr_slot, stream_attrs).map_err(llvm_err)?;
        self.b.build_unconditional_branch(launch).map_err(llvm_err)?;

        self.b.position_at_end(plain);
        self.b.build_unconditional_branch(launch).map_err(llvm_err)?;

        self.b.position_at_end(launch);
        let inherit = self.b.build_int_z_extend(redirect, i32_ty, "").map_err(llvm_err)?;
        let inherit = self.b.build_select(extended, startup_inherit, inherit, "").map_err(llvm_err)?.into_int_value();
        let extended_si = self.b.build_int_to_ptr(startup, ptr_ty, "").map_err(llvm_err)?;
        let si = self.b.build_select(extended, extended_si, si, "").map_err(llvm_err)?.into_pointer_value();
        let ordinary_group =
            self.b.build_int_compare(IntPredicate::EQ, session, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let extended_flags = self
            .b
            .build_select(ordinary_group, i32_ty.const_int(0x80600, false), i32_ty.const_int(0x80400, false), "")
            .map_err(llvm_err)?
            .into_int_value();
        let ordinary_flags = self
            .b
            .build_select(redirect, i32_ty.const_int(0x80400, false), i32_ty.const_int(0x400, false), "")
            .map_err(llvm_err)?
            .into_int_value();
        // Without a prepared startup info, `session` holds the flags of `Command.creation_flags`.
        let ordinary_flags = self.b.build_or(ordinary_flags, session, "").map_err(llvm_err)?;
        let flags =
            self.b.build_select(extended, extended_flags, ordinary_flags, "").map_err(llvm_err)?.into_int_value();
        let block = self.b.build_load(ptr_ty, env_block, "").map_err(llvm_err)?.into_pointer_value();
        let line = self.b.build_load(ptr_ty, cmdline_wide, "").map_err(llvm_err)?.into_pointer_value();
        let dir = self.b.build_load(ptr_ty, cwd_wide, "").map_err(llvm_err)?.into_pointer_value();
        let created = self
            .call(
                create,
                &[
                    ptr_ty.const_null().into(),
                    line.into(),
                    ptr_ty.const_null().into(),
                    ptr_ty.const_null().into(),
                    inherit.into(),
                    flags.into(),
                    block.into(),
                    dir.into(),
                    si.into(),
                    pi.into(),
                ],
            )?
            .expect("CreateProcessW returns a flag")
            .into_int_value();
        let created = self.truthy(created)?;
        let list = self.b.build_load(ptr_ty, streams_list, "").map_err(llvm_err)?.into_pointer_value();
        let skip_cleanup = self.b.build_is_null(list, "").map_err(llvm_err)?;
        let delete_list = self.block(f, "streams.attributes.delete");
        let checked = self.block(f, "spawn.checked");
        self.b.build_conditional_branch(skip_cleanup, checked, delete_list).map_err(llvm_err)?;
        self.b.position_at_end(delete_list);
        self.delete_windows_stream_attributes(list)?;
        self.b.build_unconditional_branch(checked).map_err(llvm_err)?;
        self.b.position_at_end(checked);
        let launched = self.block(f, "spawn.launched");
        self.b.build_conditional_branch(created, launched, fail).map_err(llvm_err)?;

        self.b.position_at_end(launched);
        let process = self.b.build_load(i64_ty, pi, "process").map_err(llvm_err)?.into_int_value();
        let thread_at = self.offset(pi, usize_ty.const_int(8, false))?;
        let thread = self.b.build_load(i64_ty, thread_at, "thread").map_err(llvm_err)?.into_int_value();
        self.call(close_handle, &[thread.into()])?;
        for i in 0..3u64 {
            let slot = handle_slot(self, i)?;
            let handle = self.b.build_load(i64_ty, slot, "").map_err(llvm_err)?.into_int_value();
            self.call(close_handle, &[handle.into()])?;
        }
        let pid_at = self.offset(pi, usize_ty.const_int(16, false))?;
        let pid = self.b.build_load(i32_ty, pid_at, "pid").map_err(llvm_err)?.into_int_value();
        let out_slot = |cg: &mut Self, at: u64| -> GenResult<PointerValue<'ctx>> {
            unsafe { cg.b.build_in_bounds_gep(i64_ty, out, &[usize_ty.const_int(at, false)], "") }.map_err(llvm_err)
        };
        let pid = self.b.build_int_z_extend(pid, i64_ty, "").map_err(llvm_err)?;
        let slot = out_slot(self, 0)?;
        self.b.build_store(slot, pid).map_err(llvm_err)?;
        let slot = out_slot(self, 1)?;
        self.b.build_store(slot, process).map_err(llvm_err)?;
        for i in 0..3u64 {
            let fd_slot = fd_slot(self, i)?;
            let fd = self.b.build_load(i32_ty, fd_slot, "").map_err(llvm_err)?.into_int_value();
            let piped =
                self.b.build_int_compare(IntPredicate::NE, fd, i32_ty.const_all_ones(), "").map_err(llvm_err)?;
            let fd = self.b.build_int_z_extend(fd, i64_ty, "").map_err(llvm_err)?;
            let value = self.b.build_select(piped, fd, i64_ty.const_zero(), "").map_err(llvm_err)?.into_int_value();
            let slot = out_slot(self, 2 + i)?;
            self.b.build_store(slot, value).map_err(llvm_err)?;
        }
        let block = self.b.build_load(ptr_ty, env_block, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[block.into()])?;
        let line = self.b.build_load(ptr_ty, cmdline_wide, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[line.into()])?;
        let dir = self.b.build_load(ptr_ty, cwd_wide, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[dir.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;

        self.b.position_at_end(fail);
        for i in 0..3u64 {
            let slot = handle_slot(self, i)?;
            let handle = self.b.build_load(i64_ty, slot, "").map_err(llvm_err)?.into_int_value();
            self.call(close_handle, &[handle.into()])?;
            let slot = fd_slot(self, i)?;
            let fd = self.b.build_load(i32_ty, slot, "").map_err(llvm_err)?.into_int_value();
            // `_close(-1)` would reach the CRT's invalid-parameter handler, so only a descriptor that was opened
            // is closed.
            let open = self.b.build_int_compare(IntPredicate::NE, fd, i32_ty.const_all_ones(), "").map_err(llvm_err)?;
            let close = self.block(f, "spawn.fail.close");
            let next = self.block(f, "spawn.fail.next");
            self.b.build_conditional_branch(open, close, next).map_err(llvm_err)?;
            self.b.position_at_end(close);
            self.call(close_fd, &[fd.into()])?;
            self.b.build_unconditional_branch(next).map_err(llvm_err)?;
            self.b.position_at_end(next);
        }
        self.b.build_unconditional_branch(fail_free).map_err(llvm_err)?;
        self.b.position_at_end(fail_free);
        let block = self.b.build_load(ptr_ty, env_block, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[block.into()])?;
        let line = self.b.build_load(ptr_ty, cmdline_wide, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[line.into()])?;
        let dir = self.b.build_load(ptr_ty, cwd_wide, "").map_err(llvm_err)?.into_pointer_value();
        self.call(free, &[dir.into()])?;
        self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(())
    }

    /// `process_wait(pid: i32, process: usize) -> i64`.
    fn process_wait(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i32_ty, i64_ty, usize_ty) = (self.i32(), self.i64(), self.usize_ty);
        let f = self.function("carrot_rt_process_wait", i64_ty.fn_type(&[i32_ty.into(), usize_ty.into()], false));
        let pid = Self::int_param(f, 0);
        let process = Self::int_param(f, 1);
        if self.windows {
            let wait = libc(self.module, "WaitForSingleObject", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
            let get =
                libc(self.module, "GetExitCodeProcess", i32_ty.fn_type(&[i64_ty.into(), self.ptr_ty.into()], false));
            let bad = self.block(f, "wait.bad");
            let waited = self.block(f, "wait.done");
            let zero =
                self.b.build_int_compare(IntPredicate::EQ, process, usize_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_conditional_branch(zero, bad, waited).map_err(llvm_err)?;
            self.b.position_at_end(waited);
            let process = self.b.build_int_truncate(process, i64_ty, "process").map_err(llvm_err)?;
            let result = self
                .call(wait, &[process.into(), i32_ty.const_int(0xFFFF_FFFF, false).into()])?
                .expect("WaitForSingleObject returns a status")
                .into_int_value();
            let failed = self
                .b
                .build_int_compare(IntPredicate::EQ, result, i32_ty.const_int(0xFFFF_FFFF, false), "")
                .map_err(llvm_err)?;
            let code = self.b.build_alloca(i32_ty, "exit.code").map_err(llvm_err)?;
            self.b.build_store(code, i32_ty.const_zero()).map_err(llvm_err)?;
            let checked = self.block(f, "wait.checked");
            self.b.build_conditional_branch(failed, bad, checked).map_err(llvm_err)?;
            self.b.position_at_end(checked);
            let got = self
                .call(get, &[process.into(), code.into()])?
                .expect("GetExitCodeProcess returns a flag")
                .into_int_value();
            let no = self.b.build_int_compare(IntPredicate::EQ, got, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let good = self.block(f, "wait.good");
            self.b.build_conditional_branch(no, bad, good).map_err(llvm_err)?;
            self.b.position_at_end(good);
            let code = self.b.build_load(i32_ty, code, "code").map_err(llvm_err)?.into_int_value();
            let code = self.b.build_int_z_extend(code, i64_ty, "code64").map_err(llvm_err)?;
            self.b.build_return(Some(&code)).map_err(llvm_err)?;
            self.b.position_at_end(bad);
            self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
            return Ok(f);
        }

        let waitpid =
            libc(self.module, "waitpid", i32_ty.fn_type(&[i32_ty.into(), self.ptr_ty.into(), i32_ty.into()], false));
        let status = self.b.build_alloca(i32_ty, "wait.status").map_err(llvm_err)?;
        self.b.build_store(status, i32_ty.const_zero()).map_err(llvm_err)?;
        let wait_loop = self.block(f, "wait.loop");
        let wait_check = self.block(f, "wait.check");
        let bad = self.block(f, "wait.bad");
        let got = self.block(f, "wait.got");
        self.b.build_unconditional_branch(wait_loop).map_err(llvm_err)?;
        self.b.position_at_end(wait_loop);
        let r = self
            .call(waitpid, &[pid.into(), status.into(), i32_ty.const_zero().into()])?
            .expect("waitpid returns a pid")
            .into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, wait_check, got).map_err(llvm_err)?;
        self.b.position_at_end(wait_check);
        let code = self.last_error(true)?;
        let interrupted =
            self.b.build_int_compare(IntPredicate::EQ, code, i32_ty.const_int(4, false), "eintr").map_err(llvm_err)?;
        self.b.build_conditional_branch(interrupted, wait_loop, bad).map_err(llvm_err)?;
        self.b.position_at_end(got);
        let s = self.b.build_load(i32_ty, status, "status").map_err(llvm_err)?.into_int_value();
        let low = self.b.build_and(s, i32_ty.const_int(0x7f, false), "").map_err(llvm_err)?;
        let exited = self.b.build_int_compare(IntPredicate::EQ, low, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let stopped =
            self.b.build_int_compare(IntPredicate::EQ, low, i32_ty.const_int(0x7f, false), "").map_err(llvm_err)?;
        let code_bb = self.block(f, "wait.exited");
        let signal_bb = self.block(f, "wait.signaled");
        let stop_bb = self.block(f, "wait.stopped");
        self.b.build_conditional_branch(exited, code_bb, signal_bb).map_err(llvm_err)?;
        self.b.position_at_end(code_bb);
        let shifted = self.b.build_right_shift(s, i32_ty.const_int(8, false), false, "").map_err(llvm_err)?;
        let code = self.b.build_and(shifted, i32_ty.const_int(0xff, false), "").map_err(llvm_err)?;
        let code = self.b.build_int_z_extend(code, i64_ty, "code64").map_err(llvm_err)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        self.b.position_at_end(signal_bb);
        let stopped_branch = self.block(f, "wait.check.stopped");
        self.b.build_conditional_branch(stopped, stop_bb, stopped_branch).map_err(llvm_err)?;
        self.b.position_at_end(stopped_branch);
        let signal = self.b.build_int_z_extend(low, i64_ty, "signal").map_err(llvm_err)?;
        let encoded = self.b.build_int_add(signal, i64_ty.const_int(1, false), "").map_err(llvm_err)?;
        let encoded = self.b.build_int_sub(i64_ty.const_zero(), encoded, "").map_err(llvm_err)?;
        self.b.build_return(Some(&encoded)).map_err(llvm_err)?;
        self.b.position_at_end(stop_bb);
        self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        self.b.build_return(Some(&i64_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    /// `process_close(process: usize)`: closes the Windows process handle.
    fn process_close(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, i64_ty, i32_ty) = (self.usize_ty, self.i64(), self.i32());
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_process_close", void.fn_type(&[usize_ty.into()], false));
        let process = Self::int_param(f, 0);
        let done = self.block(f, "close.done");
        let zero = self.b.build_int_compare(IntPredicate::EQ, process, usize_ty.const_zero(), "").map_err(llvm_err)?;
        if self.windows {
            let close = libc(self.module, "CloseHandle", i32_ty.fn_type(&[i64_ty.into()], false));
            let close_bb = self.block(f, "close.handle");
            self.b.build_conditional_branch(zero, done, close_bb).map_err(llvm_err)?;
            self.b.position_at_end(close_bb);
            let process = self.b.build_int_truncate(process, i64_ty, "").map_err(llvm_err)?;
            self.call(close, &[process.into()])?;
        } else {
            let _ = zero;
        }
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `pipe_close(handle: usize)`: closes a pipe end; handle 0 is a no-op.
    fn pipe_close(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, i32_ty) = (self.usize_ty, self.i32());
        let void = self.cx.void_type();
        let f = self.function("carrot_rt_pipe_close", void.fn_type(&[usize_ty.into()], false));
        let handle = Self::int_param(f, 0);
        let close = platform::close(self.cx, self.module, self.windows)?;
        let done = self.block(f, "pipe.close.done");
        let close_bb = self.block(f, "pipe.close.fd");
        let zero = self.b.build_int_compare(IntPredicate::EQ, handle, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(zero, done, close_bb).map_err(llvm_err)?;
        self.b.position_at_end(close_bb);
        let fd = self.b.build_int_truncate(handle, i32_ty, "fd").map_err(llvm_err)?;
        self.call(close, &[fd.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(None).map_err(llvm_err)?;
        Ok(f)
    }

    /// `pipe_write(handle: usize, ptr, len: usize) -> i32`: writes every byte; 0 on success and -1 on failure.
    fn pipe_write(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let f = self.function(
            "carrot_rt_pipe_write",
            i32_ty.fn_type(&[usize_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let fd = self.b.build_int_truncate(Self::int_param(f, 0), i32_ty, "fd").map_err(llvm_err)?;
        let ptr0 = Self::ptr_param(f, 1);
        let len0 = Self::int_param(f, 2);
        let write = platform::write(self.cx, self.module, usize_ty, self.windows)?;
        let entry = self.b.get_insert_block().expect("positioned");
        let lp = self.block(f, "write.loop");
        let body = self.block(f, "write.body");
        let next = self.block(f, "write.next");
        let done = self.block(f, "write.done");
        let failed = self.block(f, "write.failed");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let ptr = self.b.build_phi(ptr_ty, "ptr").map_err(llvm_err)?;
        let len = self.b.build_phi(usize_ty, "len").map_err(llvm_err)?;
        let len_v = len.as_basic_value().into_int_value();
        let ptr_v = ptr.as_basic_value().into_pointer_value();
        let empty = self.b.build_int_compare(IntPredicate::EQ, len_v, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, body).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let max = usize_ty.const_int(0x4000_0000, false);
        let big = self.b.build_int_compare(IntPredicate::UGT, len_v, max, "").map_err(llvm_err)?;
        let chunk = self.b.build_select(big, max, len_v, "chunk").map_err(llvm_err)?.into_int_value();
        let written = self
            .call(write, &[fd.into(), ptr_v.into(), chunk.into()])?
            .expect("write returns a count")
            .into_int_value();
        let bad = self.b.build_int_compare(IntPredicate::SLE, written, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(bad, failed, next).map_err(llvm_err)?;
        self.b.position_at_end(next);
        let ptr2 = self.offset(ptr_v, written)?;
        let len2 = self.b.build_int_sub(len_v, written, "").map_err(llvm_err)?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        ptr.add_incoming(&[(&ptr0, entry), (&ptr2, next)]);
        len.add_incoming(&[(&len0, entry), (&len2, next)]);
        self.b.position_at_end(done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        self.b.build_return(Some(&i32_ty.const_all_ones())).map_err(llvm_err)?;
        Ok(f)
    }

    /// The platform read wrapper for a pipe: `(fd, buffer, count) -> isize`. A POSIX signal can interrupt a read
    /// after it starts; retry it instead of reporting a spurious failure (issue #2257).
    fn pipe_read_fn(&mut self) -> GenResult<FunctionValue<'ctx>> {
        const NAME: &str = "carrot_rt_pipe_read";
        if let Some(f) = self.module.get_function(NAME) {
            return Ok(f);
        }
        let (i32_ty, usize_ty, ptr_ty) = (self.i32(), self.usize_ty, self.ptr_ty);
        let read = platform::read(self.cx, self.module, usize_ty, self.windows)?;
        let saved = self.b.get_insert_block().expect("the caller is positioned");
        let ty = usize_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), usize_ty.into()], false);
        let f = self.function(NAME, ty);
        let fd = Self::int_param(f, 0);
        let buf = Self::ptr_param(f, 1);
        let len = Self::int_param(f, 2);
        if self.windows {
            let n =
                self.call(read, &[fd.into(), buf.into(), len.into()])?.expect("read returns a count").into_int_value();
            self.b.build_return(Some(&n)).map_err(llvm_err)?;
            self.b.position_at_end(saved);
            return Ok(f);
        }
        let lp = self.block(f, "read.loop");
        let check = self.block(f, "read.check");
        let done = self.block(f, "read.done");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let n = self.call(read, &[fd.into(), buf.into(), len.into()])?.expect("read returns a count").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::SLT, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, check, done).map_err(llvm_err)?;
        self.b.position_at_end(check);
        let code = self.last_error(true)?;
        let interrupted =
            self.b.build_int_compare(IntPredicate::EQ, code, i32_ty.const_int(4, false), "eintr").map_err(llvm_err)?;
        self.b.build_conditional_branch(interrupted, lp, done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_return(Some(&n)).map_err(llvm_err)?;
        self.b.position_at_end(saved);
        Ok(f)
    }

    /// `(fd, buffer, count)`, returning the count as a signed `usize`.
    fn pipe_read_call(
        &mut self,
        read: FunctionValue<'ctx>,
        fd: IntValue<'ctx>,
        buf: PointerValue<'ctx>,
        count: u64,
    ) -> GenResult<IntValue<'ctx>> {
        let usize_ty = self.usize_ty;
        Ok(self
            .call(read, &[fd.into(), buf.into(), usize_ty.const_int(count, false).into()])?
            .expect("read returns a count")
            .into_int_value())
    }

    /// `pipe_read_to_string(handle: usize, out: *String) -> i32`: reads every byte left in the pipe.
    fn pipe_read_to_string(&mut self, push: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty) = (self.usize_ty, self.ptr_ty, self.i32());
        let f =
            self.function("carrot_rt_pipe_read_to_string", i32_ty.fn_type(&[usize_ty.into(), ptr_ty.into()], false));
        let out = Self::ptr_param(f, 1);
        let fd = self.b.build_int_truncate(Self::int_param(f, 0), i32_ty, "fd").map_err(llvm_err)?;
        let read = self.pipe_read_fn()?;
        let buf = self.buffer(4096)?;
        let lp = self.block(f, "read.loop");
        let got = self.block(f, "read.got");
        let done = self.block(f, "read.done");
        let failed = self.block(f, "read.failed");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let n = self.pipe_read_call(read, fd, buf, 4096)?;
        let positive = self.b.build_int_compare(IntPredicate::SGT, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let zero = self.b.build_int_compare(IntPredicate::EQ, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(positive, got, done).map_err(llvm_err)?;
        self.b.position_at_end(got);
        self.call(push, &[out.into(), buf.into(), n.into()])?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(done);
        let ended = self.block(f, "read.check.end");
        self.b.build_conditional_branch(zero, ended, failed).map_err(llvm_err)?;
        self.b.position_at_end(ended);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        let code = self.last_error(true)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `pipe_read_line(handle: usize, out: *String) -> i32`: one line without its terminator.
    fn pipe_read_line(&mut self, push: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i8_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.i8());
        let f = self.function("carrot_rt_pipe_read_line", i32_ty.fn_type(&[usize_ty.into(), ptr_ty.into()], false));
        let out = Self::ptr_param(f, 1);
        let fd = self.b.build_int_truncate(Self::int_param(f, 0), i32_ty, "fd").map_err(llvm_err)?;
        let read = self.pipe_read_fn()?;
        let byte = self.b.build_alloca(i8_ty, "line.byte").map_err(llvm_err)?;
        let lp = self.block(f, "line.loop");
        let got = self.block(f, "line.got");
        let newline = self.block(f, "line.newline");
        let strip = self.block(f, "line.strip");
        let stripped = self.block(f, "line.stripped");
        let line_done = self.block(f, "line.done");
        let eof = self.block(f, "line.eof");
        let eof_empty = self.block(f, "line.eof.empty");
        let eof_line = self.block(f, "line.eof.line");
        let failed = self.block(f, "line.failed");
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        self.b.position_at_end(lp);
        let n = self.pipe_read_call(read, fd, byte, 1)?;
        let negative = self.b.build_int_compare(IntPredicate::SLT, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let empty = self.b.build_int_compare(IntPredicate::EQ, n, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(negative, failed, got).map_err(llvm_err)?;
        self.b.position_at_end(got);
        self.b.build_conditional_branch(empty, eof, newline).map_err(llvm_err)?;
        self.b.position_at_end(newline);
        let c = self.b.build_load(i8_ty, byte, "byte").map_err(llvm_err)?.into_int_value();
        let nl = self.b.build_int_compare(IntPredicate::EQ, c, i8_ty.const_int(10, false), "").map_err(llvm_err)?;
        let push_bb = self.block(f, "line.push");
        self.b.build_conditional_branch(nl, strip, push_bb).map_err(llvm_err)?;
        self.b.position_at_end(push_bb);
        self.call(push, &[out.into(), byte.into(), usize_ty.const_int(1, false).into()])?;
        self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        // Drop the `\r` of a `\r\n` terminator.
        self.b.position_at_end(strip);
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "line.len").map_err(llvm_err)?;
        let len = self.b.build_load(usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let has = self.b.build_int_compare(IntPredicate::UGT, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(has, stripped, line_done).map_err(llvm_err)?;
        self.b.position_at_end(stripped);
        let ptr_field = self.b.build_struct_gep(self.string_ty, out, 0, "line.ptr").map_err(llvm_err)?;
        let data = self.b.build_load(ptr_ty, ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let last = self.b.build_int_sub(len, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let at = self.offset(data, last)?;
        let last_byte = self.b.build_load(i8_ty, at, "").map_err(llvm_err)?.into_int_value();
        let cr =
            self.b.build_int_compare(IntPredicate::EQ, last_byte, i8_ty.const_int(13, false), "").map_err(llvm_err)?;
        let trimmed = self.block(f, "line.trimmed");
        self.b.build_conditional_branch(cr, trimmed, line_done).map_err(llvm_err)?;
        self.b.position_at_end(trimmed);
        self.b.build_store(len_field, last).map_err(llvm_err)?;
        self.b.build_unconditional_branch(line_done).map_err(llvm_err)?;
        self.b.position_at_end(line_done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(eof);
        let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "line.len").map_err(llvm_err)?;
        let len = self.b.build_load(usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let has = self.b.build_int_compare(IntPredicate::UGT, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(has, eof_line, eof_empty).map_err(llvm_err)?;
        self.b.position_at_end(eof_line);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(eof_empty);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        let code = self.last_error(true)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// `pipe_read_both(first: usize, second: usize, out: *[String; 2]) -> i32`: reads two pipes together, so a
    /// child writing a lot to one of them cannot block the other.
    fn pipe_read_both(&mut self, push: FunctionValue<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (usize_ty, ptr_ty, i32_ty, i16_ty) = (self.usize_ty, self.ptr_ty, self.i32(), self.cx.i16_type());
        let f = self.function(
            "carrot_rt_pipe_read_both",
            i32_ty.fn_type(&[usize_ty.into(), usize_ty.into(), ptr_ty.into()], false),
        );
        let first_handle = Self::int_param(f, 0);
        let second_handle = Self::int_param(f, 1);
        let out = Self::ptr_param(f, 2);
        let out0 = unsafe { self.b.build_in_bounds_gep(self.string_ty, out, &[usize_ty.const_zero()], "out0") }
            .map_err(llvm_err)?;
        let out1 = unsafe { self.b.build_in_bounds_gep(self.string_ty, out, &[usize_ty.const_int(1, false)], "out1") }
            .map_err(llvm_err)?;
        let buf = self.buffer(4096)?;
        let open0 = self.b.build_alloca(self.i8(), "open0").map_err(llvm_err)?;
        let open1 = self.b.build_alloca(self.i8(), "open1").map_err(llvm_err)?;
        let progress = self.b.build_alloca(self.i8(), "progress").map_err(llvm_err)?;
        self.b.build_store(open0, self.i8().const_int(1, false)).map_err(llvm_err)?;
        self.b.build_store(open1, self.i8().const_int(1, false)).map_err(llvm_err)?;
        let lp = self.block(f, "both.loop");
        let done = self.block(f, "both.done");
        let failed = self.block(f, "both.failed");
        let first_check = self.block(f, "both.first.check");
        let first_eof = self.block(f, "both.first.eof");
        let first_push = self.block(f, "both.first.push");
        let second_check = self.block(f, "both.second.check");
        let second_eof = self.block(f, "both.second.eof");
        let second_push = self.block(f, "both.second.push");

        if self.windows {
            let i64_ty = self.i64();
            let get = libc(self.module, "_get_osfhandle", i64_ty.fn_type(&[i32_ty.into()], false));
            let peek = libc(
                self.module,
                "PeekNamedPipe",
                i32_ty.fn_type(
                    &[i64_ty.into(), ptr_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()],
                    false,
                ),
            );
            let sleep = libc(self.module, "Sleep", self.cx.void_type().fn_type(&[i32_ty.into()], false));
            let fd0 = self.b.build_int_truncate(first_handle, i32_ty, "fd0").map_err(llvm_err)?;
            let fd1 = self.b.build_int_truncate(second_handle, i32_ty, "fd1").map_err(llvm_err)?;
            let h0 = self.call(get, &[fd0.into()])?.expect("_get_osfhandle returns a handle").into_int_value();
            let h1 = self.call(get, &[fd1.into()])?.expect("_get_osfhandle returns a handle").into_int_value();
            let read = self.pipe_read_fn()?;
            let avail = self.b.build_alloca(i32_ty, "avail").map_err(llvm_err)?;
            let first_take = self.block(f, "both.first.take");
            let second_take = self.block(f, "both.second.take");
            let after = self.block(f, "both.after");
            let slept = self.block(f, "both.sleep");

            self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
            self.b.position_at_end(lp);
            let a = self.load_flag(open0)?;
            let b = self.load_flag(open1)?;
            let any = self.b.build_or(a, b, "any.open").map_err(llvm_err)?;
            let step = self.block(f, "both.step");
            self.b.build_conditional_branch(any, step, done).map_err(llvm_err)?;

            self.b.position_at_end(step);
            self.b.build_store(progress, self.i8().const_zero()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(first_check).map_err(llvm_err)?;

            self.b.position_at_end(first_check);
            let live = self.load_flag(open0)?;
            let first_peek = self.block(f, "both.first.peek");
            self.b.build_conditional_branch(live, first_peek, second_check).map_err(llvm_err)?;

            self.b.position_at_end(first_peek);
            self.b.build_store(avail, i32_ty.const_zero()).map_err(llvm_err)?;
            let ok = self
                .call(
                    peek,
                    &[
                        h0.into(),
                        ptr_ty.const_null().into(),
                        i32_ty.const_zero().into(),
                        ptr_ty.const_null().into(),
                        avail.into(),
                        ptr_ty.const_null().into(),
                    ],
                )?
                .expect("PeekNamedPipe returns a flag")
                .into_int_value();
            let have = self.b.build_int_compare(IntPredicate::NE, ok, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let first_have = self.block(f, "both.first.have");
            self.b.build_conditional_branch(have, first_have, first_eof).map_err(llvm_err)?;

            self.b.position_at_end(first_have);
            let n = self.b.build_load(i32_ty, avail, "").map_err(llvm_err)?.into_int_value();
            let has = self.b.build_int_compare(IntPredicate::SGT, n, i32_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_conditional_branch(has, first_take, second_check).map_err(llvm_err)?;

            self.b.position_at_end(first_take);
            let cap = self
                .b
                .build_select(
                    self.b
                        .build_int_compare(IntPredicate::UGT, n, i32_ty.const_int(4096, false), "")
                        .map_err(llvm_err)?,
                    i32_ty.const_int(4096, false),
                    n,
                    "take",
                )
                .map_err(llvm_err)?
                .into_int_value();
            let cap = self.b.build_int_z_extend(cap, usize_ty, "cap").map_err(llvm_err)?;
            let got =
                self.call(read, &[fd0.into(), buf.into(), cap.into()])?.expect("read returns a count").into_int_value();
            let positive =
                self.b.build_int_compare(IntPredicate::SGT, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let zero = self.b.build_int_compare(IntPredicate::EQ, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let read_ok = self.block(f, "both.first.read");
            let read_zero = self.block(f, "both.first.zero");
            self.b.build_conditional_branch(positive, read_ok, read_zero).map_err(llvm_err)?;
            self.b.position_at_end(read_zero);
            self.b.build_conditional_branch(zero, first_eof, failed).map_err(llvm_err)?;
            self.b.position_at_end(read_ok);
            self.call(push, &[out0.into(), buf.into(), got.into()])?;
            self.b.build_store(progress, self.i8().const_int(1, false)).map_err(llvm_err)?;
            self.b.build_unconditional_branch(first_push).map_err(llvm_err)?;

            self.b.position_at_end(first_push);
            self.b.build_unconditional_branch(second_check).map_err(llvm_err)?;
            self.b.position_at_end(first_eof);
            self.b.build_store(open0, self.i8().const_zero()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(second_check).map_err(llvm_err)?;

            self.b.position_at_end(second_check);
            let live = self.load_flag(open1)?;
            let second_peek = self.block(f, "both.second.peek");
            self.b.build_conditional_branch(live, second_peek, after).map_err(llvm_err)?;

            self.b.position_at_end(second_peek);
            self.b.build_store(avail, i32_ty.const_zero()).map_err(llvm_err)?;
            let ok = self
                .call(
                    peek,
                    &[
                        h1.into(),
                        ptr_ty.const_null().into(),
                        i32_ty.const_zero().into(),
                        ptr_ty.const_null().into(),
                        avail.into(),
                        ptr_ty.const_null().into(),
                    ],
                )?
                .expect("PeekNamedPipe returns a flag")
                .into_int_value();
            let have = self.b.build_int_compare(IntPredicate::NE, ok, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let second_have = self.block(f, "both.second.have");
            self.b.build_conditional_branch(have, second_have, second_eof).map_err(llvm_err)?;

            self.b.position_at_end(second_have);
            let n = self.b.build_load(i32_ty, avail, "").map_err(llvm_err)?.into_int_value();
            let has = self.b.build_int_compare(IntPredicate::SGT, n, i32_ty.const_zero(), "").map_err(llvm_err)?;
            self.b.build_conditional_branch(has, second_take, after).map_err(llvm_err)?;

            self.b.position_at_end(second_take);
            let cap = self
                .b
                .build_select(
                    self.b
                        .build_int_compare(IntPredicate::UGT, n, i32_ty.const_int(4096, false), "")
                        .map_err(llvm_err)?,
                    i32_ty.const_int(4096, false),
                    n,
                    "take",
                )
                .map_err(llvm_err)?
                .into_int_value();
            let cap = self.b.build_int_z_extend(cap, usize_ty, "cap").map_err(llvm_err)?;
            let got =
                self.call(read, &[fd1.into(), buf.into(), cap.into()])?.expect("read returns a count").into_int_value();
            let positive =
                self.b.build_int_compare(IntPredicate::SGT, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let zero = self.b.build_int_compare(IntPredicate::EQ, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let read_ok = self.block(f, "both.second.read");
            let read_zero = self.block(f, "both.second.zero");
            self.b.build_conditional_branch(positive, read_ok, read_zero).map_err(llvm_err)?;
            self.b.position_at_end(read_zero);
            self.b.build_conditional_branch(zero, second_eof, failed).map_err(llvm_err)?;
            self.b.position_at_end(read_ok);
            self.call(push, &[out1.into(), buf.into(), got.into()])?;
            self.b.build_store(progress, self.i8().const_int(1, false)).map_err(llvm_err)?;
            self.b.build_unconditional_branch(second_push).map_err(llvm_err)?;

            self.b.position_at_end(second_push);
            self.b.build_unconditional_branch(after).map_err(llvm_err)?;
            self.b.position_at_end(second_eof);
            self.b.build_store(open1, self.i8().const_zero()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(after).map_err(llvm_err)?;

            self.b.position_at_end(after);
            let moved = self.load_flag(progress)?;
            let idle = self.b.build_not(moved, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(idle, slept, lp).map_err(llvm_err)?;
            self.b.position_at_end(slept);
            self.call(sleep, &[i32_ty.const_int(1, false).into()])?;
            self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        } else {
            let pollfd_ty = self.cx.struct_type(&[i32_ty.into(), i16_ty.into(), i16_ty.into()], false);
            let array_ty = pollfd_ty.array_type(2);
            let pollfds = self.b.build_alloca(array_ty, "pollfds").map_err(llvm_err)?;
            let entry = |cg: &mut Self, i: u64| -> GenResult<PointerValue<'ctx>> {
                unsafe {
                    cg.b.build_in_bounds_gep(
                        array_ty,
                        pollfds,
                        &[usize_ty.const_zero(), usize_ty.const_int(i, false)],
                        "",
                    )
                }
                .map_err(llvm_err)
            };
            for (i, handle) in [first_handle, second_handle].into_iter().enumerate() {
                let p = entry(self, i as u64)?;
                let fd_field = self.b.build_struct_gep(pollfd_ty, p, 0, "").map_err(llvm_err)?;
                let events = self.b.build_struct_gep(pollfd_ty, p, 1, "").map_err(llvm_err)?;
                let revents = self.b.build_struct_gep(pollfd_ty, p, 2, "").map_err(llvm_err)?;
                let fd = self.b.build_int_truncate(handle, i32_ty, "fd").map_err(llvm_err)?;
                self.b.build_store(fd_field, fd).map_err(llvm_err)?;
                self.b.build_store(events, i16_ty.const_int(1, false)).map_err(llvm_err)?;
                self.b.build_store(revents, i16_ty.const_zero()).map_err(llvm_err)?;
            }
            let poll =
                libc(self.module, "poll", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), i32_ty.into()], false));
            let read = self.pipe_read_fn()?;
            let fd0 = self.b.build_int_truncate(first_handle, i32_ty, "fd0").map_err(llvm_err)?;
            let fd1 = self.b.build_int_truncate(second_handle, i32_ty, "fd1").map_err(llvm_err)?;
            let ready0 = self.b.build_alloca(i32_ty, "ready0").map_err(llvm_err)?;
            let ready1 = self.b.build_alloca(i32_ty, "ready1").map_err(llvm_err)?;
            let first_read = self.block(f, "both.first.read");
            let second_read = self.block(f, "both.second.read");

            self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
            self.b.position_at_end(lp);
            let a = self.load_flag(open0)?;
            let b = self.load_flag(open1)?;
            let any = self.b.build_or(a, b, "any.open").map_err(llvm_err)?;
            let step = self.block(f, "both.step");
            self.b.build_conditional_branch(any, step, done).map_err(llvm_err)?;

            self.b.position_at_end(step);
            let r = self
                .call(poll, &[pollfds.into(), usize_ty.const_int(2, false).into(), i32_ty.const_all_ones().into()])?
                .expect("poll returns a count")
                .into_int_value();
            let bad = self.b.build_int_compare(IntPredicate::SLT, r, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let poll_check = self.block(f, "both.poll.check");
            let polled = self.block(f, "both.polled");
            self.b.build_conditional_branch(bad, poll_check, polled).map_err(llvm_err)?;

            self.b.position_at_end(poll_check);
            let code = self.last_error(true)?;
            let interrupted = self
                .b
                .build_int_compare(IntPredicate::EQ, code, i32_ty.const_int(4, false), "eintr")
                .map_err(llvm_err)?;
            self.b.build_conditional_branch(interrupted, lp, failed).map_err(llvm_err)?;

            self.b.position_at_end(polled);
            let first = entry(self, 0)?;
            let first_revents = self.b.build_struct_gep(pollfd_ty, first, 2, "").map_err(llvm_err)?;
            let revents = self.b.build_load(i16_ty, first_revents, "").map_err(llvm_err)?.into_int_value();
            let revents = self.b.build_int_z_extend(revents, i32_ty, "").map_err(llvm_err)?;
            self.b.build_store(ready0, revents).map_err(llvm_err)?;
            let second = entry(self, 1)?;
            let second_revents = self.b.build_struct_gep(pollfd_ty, second, 2, "").map_err(llvm_err)?;
            let revents = self.b.build_load(i16_ty, second_revents, "").map_err(llvm_err)?.into_int_value();
            let revents = self.b.build_int_z_extend(revents, i32_ty, "").map_err(llvm_err)?;
            self.b.build_store(ready1, revents).map_err(llvm_err)?;
            self.b.build_unconditional_branch(first_check).map_err(llvm_err)?;

            self.b.position_at_end(first_check);
            let live = self.load_flag(open0)?;
            let revents = self.b.build_load(i32_ty, ready0, "").map_err(llvm_err)?.into_int_value();
            let ready =
                self.b.build_int_compare(IntPredicate::NE, revents, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let go = self.b.build_and(live, ready, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(go, first_read, second_check).map_err(llvm_err)?;

            self.b.position_at_end(first_read);
            let got = self.pipe_read_call(read, fd0, buf, 4096)?;
            let positive =
                self.b.build_int_compare(IntPredicate::SGT, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let zero = self.b.build_int_compare(IntPredicate::EQ, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let read_ok = self.block(f, "both.first.got");
            let read_zero = self.block(f, "both.first.zero");
            self.b.build_conditional_branch(positive, read_ok, read_zero).map_err(llvm_err)?;
            self.b.position_at_end(read_zero);
            self.b.build_conditional_branch(zero, first_eof, failed).map_err(llvm_err)?;
            self.b.position_at_end(read_ok);
            self.call(push, &[out0.into(), buf.into(), got.into()])?;
            self.b.build_unconditional_branch(first_push).map_err(llvm_err)?;

            self.b.position_at_end(first_push);
            self.b.build_unconditional_branch(second_check).map_err(llvm_err)?;
            self.b.position_at_end(first_eof);
            self.b.build_store(open0, self.i8().const_zero()).map_err(llvm_err)?;
            let first = entry(self, 0)?;
            let fd_field = self.b.build_struct_gep(pollfd_ty, first, 0, "").map_err(llvm_err)?;
            self.b.build_store(fd_field, i32_ty.const_all_ones()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(second_check).map_err(llvm_err)?;

            self.b.position_at_end(second_check);
            let live = self.load_flag(open1)?;
            let revents = self.b.build_load(i32_ty, ready1, "").map_err(llvm_err)?.into_int_value();
            let ready =
                self.b.build_int_compare(IntPredicate::NE, revents, i32_ty.const_zero(), "").map_err(llvm_err)?;
            let go = self.b.build_and(live, ready, "").map_err(llvm_err)?;
            self.b.build_conditional_branch(go, second_read, lp).map_err(llvm_err)?;

            self.b.position_at_end(second_read);
            let got = self.pipe_read_call(read, fd1, buf, 4096)?;
            let positive =
                self.b.build_int_compare(IntPredicate::SGT, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let zero = self.b.build_int_compare(IntPredicate::EQ, got, usize_ty.const_zero(), "").map_err(llvm_err)?;
            let read_ok = self.block(f, "both.second.got");
            let read_zero = self.block(f, "both.second.zero");
            self.b.build_conditional_branch(positive, read_ok, read_zero).map_err(llvm_err)?;
            self.b.position_at_end(read_zero);
            self.b.build_conditional_branch(zero, second_eof, failed).map_err(llvm_err)?;
            self.b.position_at_end(read_ok);
            self.call(push, &[out1.into(), buf.into(), got.into()])?;
            self.b.build_unconditional_branch(second_push).map_err(llvm_err)?;

            self.b.position_at_end(second_push);
            self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
            self.b.position_at_end(second_eof);
            self.b.build_store(open1, self.i8().const_zero()).map_err(llvm_err)?;
            let second = entry(self, 1)?;
            let fd_field = self.b.build_struct_gep(pollfd_ty, second, 0, "").map_err(llvm_err)?;
            self.b.build_store(fd_field, i32_ty.const_all_ones()).map_err(llvm_err)?;
            self.b.build_unconditional_branch(lp).map_err(llvm_err)?;
        }

        self.b.position_at_end(done);
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        self.b.position_at_end(failed);
        let code = self.last_error(true)?;
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        Ok(f)
    }

    /// Whether `ptr[0..len]` contains `byte` (libc `memchr`).
    fn has_byte(&mut self, ptr: PointerValue<'ctx>, len: IntValue<'ctx>, byte: u8) -> GenResult<IntValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let memchr =
            libc(self.module, "memchr", ptr_ty.fn_type(&[ptr_ty.into(), i32_ty.into(), usize_ty.into()], false));
        let found = self
            .call(memchr, &[ptr.into(), i32_ty.const_int(u64::from(byte), false).into(), len.into()])?
            .expect("memchr returns a pointer")
            .into_pointer_value();
        let null = self.b.build_is_null(found, "").map_err(llvm_err)?;
        self.b.build_not(null, "").map_err(llvm_err)
    }

    /// Stores the `{ ptr, len, cap }` words of a byte list at `out`.
    fn store_byte_list(
        &mut self,
        out: PointerValue<'ctx>,
        ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let f0 = self.b.build_struct_gep(self.string_ty, out, 0, "").map_err(llvm_err)?;
        let f1 = self.b.build_struct_gep(self.string_ty, out, 1, "").map_err(llvm_err)?;
        let f2 = self.b.build_struct_gep(self.string_ty, out, 2, "").map_err(llvm_err)?;
        self.b.build_store(f0, ptr).map_err(llvm_err)?;
        self.b.build_store(f1, len).map_err(llvm_err)?;
        self.b.build_store(f2, len).map_err(llvm_err)?;
        Ok(())
    }

    /// Copies `len` bytes from `src` into a fresh Carrot allocation and stores it at `out`. No bytes make the empty
    /// list, with no buffer: a list frees its buffer only when its capacity is above zero (`std/src/list.ct`), so a
    /// buffer allocated for zero bytes leaked (reading an empty environment variable did, issue #940).
    fn copy_to_byte_list(
        &mut self,
        out: PointerValue<'ctx>,
        src: PointerValue<'ctx>,
        len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let entry = self.b.get_insert_block().expect("positioned");
        let f = entry.get_parent().expect("positioned in a function");
        let copy = self.block(f, "bytes.copy");
        let done = self.block(f, "bytes.done");
        let empty =
            self.b.build_int_compare(IntPredicate::EQ, len, self.usize_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(empty, done, copy).map_err(llvm_err)?;
        self.b.position_at_end(copy);
        let buf = self.call_rt_alloc(len)?;
        self.b.build_memcpy(buf, 1, src, 1, len).map_err(llvm_err)?;
        let copied = self.b.get_insert_block().expect("positioned");
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        let ptr = self.b.build_phi(self.ptr_ty, "bytes.ptr").map_err(llvm_err)?;
        ptr.add_incoming(&[(&self.ptr_ty.const_null(), entry), (&buf, copied)]);
        self.store_byte_list(out, ptr.as_basic_value().into_pointer_value(), len)
    }

    /// Stores an empty list at `out` and returns zero from the current function.
    fn return_missing(&mut self, out: PointerValue<'ctx>) -> GenResult<()> {
        let zero = self.string_ty.const_zero();
        self.b.build_store(out, zero).map_err(llvm_err)?;
        self.b.build_return(Some(&self.i32().const_zero())).map_err(llvm_err)?;
        Ok(())
    }

    /// `env_get(name, name_len, out: *List<u8>) -> i32`: copies the value's bytes into `out`; 1 when the variable
    /// exists. A name with an embedded NUL can never name an entry.
    fn env_get(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let f =
            self.function("carrot_rt_env_get", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into()], false));
        let (name, name_len, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        let nul = self.has_byte(name, name_len, 0)?;
        let found = self.block(f, "env.get");
        let missing = self.block(f, "env.missing");
        self.b.build_conditional_branch(nul, missing, found).map_err(llvm_err)?;
        self.b.position_at_end(missing);
        self.return_missing(out)?;
        self.b.position_at_end(found);
        if self.windows {
            self.env_get_windows(f, name, name_len, out)?;
        } else {
            self.env_get_unix(f, name, name_len, out)?;
        }
        Ok(f)
    }

    fn env_get_unix(
        &mut self,
        f: FunctionValue<'ctx>,
        name: PointerValue<'ctx>,
        name_len: IntValue<'ctx>,
        out: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let getenv = libc(self.module, "getenv", ptr_ty.fn_type(&[ptr_ty.into()], false));
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let cname = self.cstring_of(name, name_len, malloc)?;
        let value = self.call(getenv, &[cname.into()])?.expect("getenv returns a pointer").into_pointer_value();
        self.call(free, &[cname.into()])?;
        let null = self.b.build_is_null(value, "").map_err(llvm_err)?;
        let present = self.block(f, "env.present");
        let missing = self.block(f, "env.unset");
        self.b.build_conditional_branch(null, missing, present).map_err(llvm_err)?;
        self.b.position_at_end(missing);
        self.return_missing(out)?;
        self.b.position_at_end(present);
        let len = self.call(strlen, &[value.into()])?.expect("strlen returns a size").into_int_value();
        self.copy_to_byte_list(out, value, len)?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        Ok(())
    }

    fn env_get_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        name: PointerValue<'ctx>,
        name_len: IntValue<'ctx>,
        out: PointerValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let get = libc(
            self.module,
            "GetEnvironmentVariableW",
            i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), i32_ty.into()], false),
        );
        let units = self.b.build_alloca(usize_ty, "env.name.units").map_err(llvm_err)?;
        let wide_name = self.utf8_to_wide(name, name_len, units)?;
        let wide_null = self.b.build_is_null(wide_name, "").map_err(llvm_err)?;
        let lookup = self.block(f, "env.lookup");
        let fail = self.block(f, "env.fail");
        self.b.build_conditional_branch(wide_null, fail, lookup).map_err(llvm_err)?;
        self.b.position_at_end(lookup);
        let needed = self
            .call(get, &[wide_name.into(), ptr_ty.const_null().into(), i32_ty.const_zero().into()])?
            .expect("GetEnvironmentVariableW returns a size")
            .into_int_value();
        let none = self.b.build_int_compare(IntPredicate::EQ, needed, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let alloc = self.block(f, "env.alloc");
        let free_name = self.block(f, "env.free.name");
        self.b.build_conditional_branch(none, free_name, alloc).map_err(llvm_err)?;
        self.b.position_at_end(free_name);
        self.call(free, &[wide_name.into()])?;
        self.b.build_unconditional_branch(fail).map_err(llvm_err)?;
        self.b.position_at_end(alloc);
        let units_needed = self.b.build_int_z_extend(needed, usize_ty, "").map_err(llvm_err)?;
        let size = self.b.build_int_mul(units_needed, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let wbuf = self.call(malloc, &[size.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let buf_null = self.b.build_is_null(wbuf, "").map_err(llvm_err)?;
        let second = self.block(f, "env.second");
        self.b.build_conditional_branch(buf_null, free_name, second).map_err(llvm_err)?;
        self.b.position_at_end(second);
        let n = self
            .call(get, &[wide_name.into(), wbuf.into(), needed.into()])?
            .expect("GetEnvironmentVariableW returns a length")
            .into_int_value();
        self.call(free, &[wide_name.into()])?;
        let empty = self.b.build_int_compare(IntPredicate::EQ, n, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let check_empty = self.block(f, "env.check.empty");
        let convert = self.block(f, "env.convert");
        self.b.build_conditional_branch(empty, check_empty, convert).map_err(llvm_err)?;
        self.b.position_at_end(check_empty);
        // A value of length zero is an empty variable when the first call asked for one WCHAR (the terminator)
        // and a variable that disappeared otherwise.
        let vanished =
            self.b.build_int_compare(IntPredicate::UGT, needed, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let empty_ok = self.block(f, "env.empty");
        let free_buf = self.block(f, "env.free.buf");
        self.b.build_conditional_branch(vanished, free_buf, empty_ok).map_err(llvm_err)?;
        self.b.position_at_end(free_buf);
        self.call(free, &[wbuf.into()])?;
        self.b.build_unconditional_branch(fail).map_err(llvm_err)?;
        self.b.position_at_end(empty_ok);
        self.call(free, &[wbuf.into()])?;
        let zero = self.string_ty.const_zero();
        self.b.build_store(out, zero).map_err(llvm_err)?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(convert);
        let bytes = self.b.build_alloca(usize_ty, "env.bytes").map_err(llvm_err)?;
        let data = self.wide_to_utf8(wbuf, n, bytes)?;
        self.call(free, &[wbuf.into()])?;
        let data_null = self.b.build_is_null(data, "").map_err(llvm_err)?;
        let copy = self.block(f, "env.copy");
        self.b.build_conditional_branch(data_null, fail, copy).map_err(llvm_err)?;
        self.b.position_at_end(copy);
        let len = self.b.build_load(usize_ty, bytes, "env.len").map_err(llvm_err)?.into_int_value();
        self.copy_to_byte_list(out, data, len)?;
        self.call(free, &[data.into()])?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.return_missing(out)?;
        Ok(())
    }

    /// `env_set(name, name_len, value, value_len) -> i32`: 0 on success, 1 for an invalid name, 2 for an invalid
    /// value (an embedded NUL, or on Windows bytes that are not UTF-8), and 3 when the system refuses.
    fn env_set(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let f = self.function(
            "carrot_rt_env_set",
            i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into(), ptr_ty.into(), usize_ty.into()], false),
        );
        let (name, name_len, value, value_len) =
            (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2), Self::int_param(f, 3));
        let empty =
            self.b.build_int_compare(IntPredicate::EQ, name_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let eq = self.has_byte(name, name_len, b'=')?;
        let nul = self.has_byte(name, name_len, 0)?;
        let bad = self.b.build_or(self.b.build_or(empty, eq, "").map_err(llvm_err)?, nul, "").map_err(llvm_err)?;
        let bad_name = self.block(f, "env.bad.name");
        let check_value = self.block(f, "env.check.value");
        self.b.build_conditional_branch(bad, bad_name, check_value).map_err(llvm_err)?;
        self.b.position_at_end(bad_name);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(check_value);
        let vnul = self.has_byte(value, value_len, 0)?;
        let bad_value = self.block(f, "env.bad.value");
        let store = self.block(f, "env.store");
        self.b.build_conditional_branch(vnul, bad_value, store).map_err(llvm_err)?;
        self.b.position_at_end(bad_value);
        self.b.build_return(Some(&i32_ty.const_int(2, false))).map_err(llvm_err)?;
        self.b.position_at_end(store);
        if self.windows {
            self.env_set_windows(f, name, name_len, value, value_len)?;
        } else {
            self.env_set_unix(name, name_len, value, value_len)?;
        }
        Ok(f)
    }

    fn env_set_unix(
        &mut self,
        name: PointerValue<'ctx>,
        name_len: IntValue<'ctx>,
        value: PointerValue<'ctx>,
        value_len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let setenv = libc(self.module, "setenv", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), i32_ty.into()], false));
        let cname = self.cstring_of(name, name_len, malloc)?;
        let cvalue = self.cstring_of(value, value_len, malloc)?;
        let rc = self
            .call(setenv, &[cname.into(), cvalue.into(), i32_ty.const_int(1, false).into()])?
            .expect("setenv returns an int")
            .into_int_value();
        self.call(free, &[cname.into()])?;
        self.call(free, &[cvalue.into()])?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let status = self.b.build_select(ok, i32_ty.const_zero(), i32_ty.const_int(3, false), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    fn env_set_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        name: PointerValue<'ctx>,
        name_len: IntValue<'ctx>,
        value: PointerValue<'ctx>,
        value_len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let set = libc(self.module, "SetEnvironmentVariableW", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let units = self.b.build_alloca(usize_ty, "env.name.units").map_err(llvm_err)?;
        let wide_name = self.utf8_to_wide(name, name_len, units)?;
        let name_null = self.b.build_is_null(wide_name, "").map_err(llvm_err)?;
        let bad_name = self.block(f, "env.bad.name.utf8");
        let value_bb = self.block(f, "env.value.utf8");
        self.b.build_conditional_branch(name_null, bad_name, value_bb).map_err(llvm_err)?;
        self.b.position_at_end(bad_name);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(value_bb);
        let vunits = self.b.build_alloca(usize_ty, "env.value.units").map_err(llvm_err)?;
        let wide_value = self.utf8_to_wide(value, value_len, vunits)?;
        let value_null = self.b.build_is_null(wide_value, "").map_err(llvm_err)?;
        let bad_value = self.block(f, "env.bad.value.utf8");
        let call_set = self.block(f, "env.call.set");
        self.b.build_conditional_branch(value_null, bad_value, call_set).map_err(llvm_err)?;
        self.b.position_at_end(bad_value);
        self.call(free, &[wide_name.into()])?;
        self.b.build_return(Some(&i32_ty.const_int(2, false))).map_err(llvm_err)?;
        self.b.position_at_end(call_set);
        let rc = self
            .call(set, &[wide_name.into(), wide_value.into()])?
            .expect("SetEnvironmentVariableW returns a flag")
            .into_int_value();
        self.call(free, &[wide_name.into()])?;
        self.call(free, &[wide_value.into()])?;
        let failed = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let status =
            self.b.build_select(failed, i32_ty.const_int(3, false), i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    /// `env_remove(name, name_len) -> i32`: 0 on success, 1 for an invalid name, and 3 when the system refuses.
    fn env_remove(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let f = self.function("carrot_rt_env_remove", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let (name, name_len) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let empty =
            self.b.build_int_compare(IntPredicate::EQ, name_len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let eq = self.has_byte(name, name_len, b'=')?;
        let nul = self.has_byte(name, name_len, 0)?;
        let bad = self.b.build_or(self.b.build_or(empty, eq, "").map_err(llvm_err)?, nul, "").map_err(llvm_err)?;
        let bad_name = self.block(f, "env.remove.bad.name");
        let remove = self.block(f, "env.remove.do");
        self.b.build_conditional_branch(bad, bad_name, remove).map_err(llvm_err)?;
        self.b.position_at_end(bad_name);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(remove);
        if self.windows {
            self.env_remove_windows(f, name, name_len)?;
        } else {
            self.env_remove_unix(name, name_len)?;
        }
        Ok(f)
    }

    fn env_remove_unix(&mut self, name: PointerValue<'ctx>, name_len: IntValue<'ctx>) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let unsetenv = libc(self.module, "unsetenv", i32_ty.fn_type(&[ptr_ty.into()], false));
        let cname = self.cstring_of(name, name_len, malloc)?;
        let rc = self.call(unsetenv, &[cname.into()])?.expect("unsetenv returns an int").into_int_value();
        self.call(free, &[cname.into()])?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let status = self.b.build_select(ok, i32_ty.const_zero(), i32_ty.const_int(3, false), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    fn env_remove_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        name: PointerValue<'ctx>,
        name_len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let set = libc(self.module, "SetEnvironmentVariableW", i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
        let last_error = libc(self.module, "GetLastError", i32_ty.fn_type(&[], false));
        let units = self.b.build_alloca(usize_ty, "env.name.units").map_err(llvm_err)?;
        let wide_name = self.utf8_to_wide(name, name_len, units)?;
        let name_null = self.b.build_is_null(wide_name, "").map_err(llvm_err)?;
        let bad_name = self.block(f, "env.remove.bad.utf8");
        let call_set = self.block(f, "env.remove.set");
        self.b.build_conditional_branch(name_null, bad_name, call_set).map_err(llvm_err)?;
        self.b.position_at_end(bad_name);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(call_set);
        let rc = self
            .call(set, &[wide_name.into(), ptr_ty.const_null().into()])?
            .expect("SetEnvironmentVariableW returns a flag")
            .into_int_value();
        let error = self.call(last_error, &[])?.expect("GetLastError returns a code").into_int_value();
        self.call(free, &[wide_name.into()])?;
        // Deleting a variable that is not there is a success, as it is on Unix.
        let failed = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let absent =
            self.b.build_int_compare(IntPredicate::EQ, error, i32_ty.const_int(203, false), "").map_err(llvm_err)?;
        let ok = self.b.build_or(self.b.build_not(failed, "").map_err(llvm_err)?, absent, "").map_err(llvm_err)?;
        let status = self.b.build_select(ok, i32_ty.const_zero(), i32_ty.const_int(3, false), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    /// `current_dir(out: *List<u8>) -> i32`: copies the working directory's bytes into `out`; 1 when read.
    fn current_dir(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, i32_ty) = (self.ptr_ty, self.i32());
        let f = self.function("carrot_rt_current_dir", i32_ty.fn_type(&[ptr_ty.into()], false));
        let out = Self::ptr_param(f, 0);
        if self.windows {
            self.current_dir_windows(f, out)?;
        } else {
            self.current_dir_unix(f, out)?;
        }
        Ok(f)
    }

    fn current_dir_unix(&mut self, f: FunctionValue<'ctx>, out: PointerValue<'ctx>) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let getcwd = libc(self.module, "getcwd", ptr_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let strlen = platform::strlen(self.cx, self.module, usize_ty);
        let buf = self
            .call(getcwd, &[ptr_ty.const_null().into(), usize_ty.const_zero().into()])?
            .expect("getcwd returns a pointer")
            .into_pointer_value();
        let null = self.b.build_is_null(buf, "").map_err(llvm_err)?;
        let read = self.block(f, "cwd.read");
        let missing = self.block(f, "cwd.missing");
        self.b.build_conditional_branch(null, missing, read).map_err(llvm_err)?;
        self.b.position_at_end(missing);
        self.return_missing(out)?;
        self.b.position_at_end(read);
        let len = self.call(strlen, &[buf.into()])?.expect("strlen returns a size").into_int_value();
        self.copy_to_byte_list(out, buf, len)?;
        self.call(free, &[buf.into()])?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        Ok(())
    }

    fn current_dir_windows(&mut self, f: FunctionValue<'ctx>, out: PointerValue<'ctx>) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let get = libc(self.module, "GetCurrentDirectoryW", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into()], false));
        let needed = self
            .call(get, &[i32_ty.const_zero().into(), ptr_ty.const_null().into()])?
            .expect("GetCurrentDirectoryW returns a size")
            .into_int_value();
        let none = self.b.build_int_compare(IntPredicate::EQ, needed, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let alloc = self.block(f, "cwd.alloc");
        let missing = self.block(f, "cwd.missing");
        self.b.build_conditional_branch(none, missing, alloc).map_err(llvm_err)?;
        self.b.position_at_end(alloc);
        let units = self.b.build_int_z_extend(needed, usize_ty, "").map_err(llvm_err)?;
        let size = self.b.build_int_mul(units, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let wbuf = self.call(malloc, &[size.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let buf_null = self.b.build_is_null(wbuf, "").map_err(llvm_err)?;
        let read = self.block(f, "cwd.read");
        self.b.build_conditional_branch(buf_null, missing, read).map_err(llvm_err)?;
        self.b.position_at_end(read);
        let n = self
            .call(get, &[needed.into(), wbuf.into()])?
            .expect("GetCurrentDirectoryW returns a length")
            .into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::EQ, n, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let convert = self.block(f, "cwd.convert");
        let free_buf = self.block(f, "cwd.free");
        self.b.build_conditional_branch(failed, free_buf, convert).map_err(llvm_err)?;
        self.b.position_at_end(free_buf);
        self.call(free, &[wbuf.into()])?;
        self.b.build_unconditional_branch(missing).map_err(llvm_err)?;
        self.b.position_at_end(convert);
        let bytes = self.b.build_alloca(usize_ty, "cwd.bytes").map_err(llvm_err)?;
        let data = self.wide_to_utf8(wbuf, n, bytes)?;
        self.call(free, &[wbuf.into()])?;
        let data_null = self.b.build_is_null(data, "").map_err(llvm_err)?;
        let copy = self.block(f, "cwd.copy");
        self.b.build_conditional_branch(data_null, missing, copy).map_err(llvm_err)?;
        self.b.position_at_end(copy);
        let len = self.b.build_load(usize_ty, bytes, "cwd.len").map_err(llvm_err)?.into_int_value();
        self.copy_to_byte_list(out, data, len)?;
        self.call(free, &[data.into()])?;
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(missing);
        self.return_missing(out)?;
        Ok(())
    }

    /// `set_current_dir(path, path_len) -> i32`: 0 on success, 1 for an invalid path, and 3 when the system refuses.
    fn set_current_dir(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let f = self.function("carrot_rt_set_current_dir", i32_ty.fn_type(&[ptr_ty.into(), usize_ty.into()], false));
        let (path, path_len) = (Self::ptr_param(f, 0), Self::int_param(f, 1));
        let nul = self.has_byte(path, path_len, 0)?;
        let bad = self.block(f, "cwd.bad");
        let change = self.block(f, "cwd.change");
        self.b.build_conditional_branch(nul, bad, change).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(change);
        if self.windows {
            self.set_current_dir_windows(f, path, path_len)?;
        } else {
            self.set_current_dir_unix(path, path_len)?;
        }
        Ok(f)
    }

    fn set_current_dir_unix(&mut self, path: PointerValue<'ctx>, path_len: IntValue<'ctx>) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let chdir = libc(self.module, "chdir", i32_ty.fn_type(&[ptr_ty.into()], false));
        let cpath = self.cstring_of(path, path_len, malloc)?;
        let rc = self.call(chdir, &[cpath.into()])?.expect("chdir returns an int").into_int_value();
        self.call(free, &[cpath.into()])?;
        let ok = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let status = self.b.build_select(ok, i32_ty.const_zero(), i32_ty.const_int(3, false), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    fn set_current_dir_windows(
        &mut self,
        f: FunctionValue<'ctx>,
        path: PointerValue<'ctx>,
        path_len: IntValue<'ctx>,
    ) -> GenResult<()> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let set = libc(self.module, "SetCurrentDirectoryW", i32_ty.fn_type(&[ptr_ty.into()], false));
        let units = self.b.build_alloca(usize_ty, "cwd.units").map_err(llvm_err)?;
        let wide = self.utf8_to_wide(path, path_len, units)?;
        let wide_null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        let bad = self.block(f, "cwd.bad.utf8");
        let call_set = self.block(f, "cwd.call.set");
        self.b.build_conditional_branch(wide_null, bad, call_set).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        self.b.build_return(Some(&i32_ty.const_int(1, false))).map_err(llvm_err)?;
        self.b.position_at_end(call_set);
        let rc = self.call(set, &[wide.into()])?.expect("SetCurrentDirectoryW returns a flag").into_int_value();
        self.call(free, &[wide.into()])?;
        let failed = self.b.build_int_compare(IntPredicate::EQ, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let status =
            self.b.build_select(failed, i32_ty.const_int(3, false), i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_return(Some(&status)).map_err(llvm_err)?;
        Ok(())
    }

    /// Converts UTF-8 bytes to a `malloc`ed NUL-terminated UTF-16 string. Returns a null pointer at run time when
    /// the bytes are not valid UTF-8 or the allocation fails, and stores the code-unit count in `units_out`.
    fn utf8_to_wide(
        &mut self,
        ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        units_out: PointerValue<'ctx>,
    ) -> GenResult<PointerValue<'ctx>> {
        self.utf8_to_wide_status(ptr, len, units_out, None)
    }

    fn utf8_to_wide_status(
        &mut self,
        ptr: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        units_out: PointerValue<'ctx>,
        error: Option<PointerValue<'ctx>>,
    ) -> GenResult<PointerValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let convert = libc(
            self.module,
            "MultiByteToWideChar",
            i32_ty.fn_type(
                &[i32_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()],
                false,
            ),
        );
        let f = self.b.get_insert_block().and_then(|b| b.get_parent()).expect("positioned in a function");
        let result = self.b.build_alloca(ptr_ty, "wide.out").map_err(llvm_err)?;
        self.b.build_store(result, ptr_ty.const_null()).map_err(llvm_err)?;
        self.b.build_store(units_out, usize_ty.const_zero()).map_err(llvm_err)?;
        if let Some(error) = error {
            let oom = i32_ty.const_int(u64::from(ERROR_NOT_ENOUGH_MEMORY), false);
            self.b.build_store(error, oom).map_err(llvm_err)?;
        }
        let done = self.block(f, "wide.done");
        // An empty string has no code units, and `MultiByteToWideChar` reports zero for it; allocate the
        // terminating NUL directly.
        let empty = self.b.build_int_compare(IntPredicate::EQ, len, usize_ty.const_zero(), "").map_err(llvm_err)?;
        let empty_bb = self.block(f, "wide.empty");
        let count = self.block(f, "wide.count");
        self.b.build_conditional_branch(empty, empty_bb, count).map_err(llvm_err)?;
        self.b.position_at_end(empty_bb);
        let two = usize_ty.const_int(2, false);
        let zero_wide = self.call(malloc, &[two.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let zero_null = self.b.build_is_null(zero_wide, "").map_err(llvm_err)?;
        let empty_store = self.block(f, "wide.empty.store");
        self.b.build_conditional_branch(zero_null, done, empty_store).map_err(llvm_err)?;
        self.b.position_at_end(empty_store);
        self.b.build_store(zero_wide, self.cx.i16_type().const_zero()).map_err(llvm_err)?;
        self.b.build_store(result, zero_wide).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(count);
        let (code_page, flags) = (i32_ty.const_int(65001, false), i32_ty.const_int(0x8, false));
        let len32 = self.b.build_int_truncate(len, i32_ty, "").map_err(llvm_err)?;
        let needed = self
            .call(
                convert,
                &[
                    code_page.into(),
                    flags.into(),
                    ptr.into(),
                    len32.into(),
                    ptr_ty.const_null().into(),
                    i32_ty.const_zero().into(),
                ],
            )?
            .expect("MultiByteToWideChar returns a count")
            .into_int_value();
        let none = self.b.build_int_compare(IntPredicate::EQ, needed, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let alloc = self.block(f, "wide.alloc");
        if let Some(error) = error {
            let invalid = self.block(f, "wide.invalid");
            self.b.build_conditional_branch(none, invalid, alloc).map_err(llvm_err)?;
            self.b.position_at_end(invalid);
            self.b.build_store(error, self.last_win32_error()?).map_err(llvm_err)?;
            self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        } else {
            self.b.build_conditional_branch(none, done, alloc).map_err(llvm_err)?;
        }
        self.b.position_at_end(alloc);
        let units = self.b.build_int_z_extend(needed, usize_ty, "").map_err(llvm_err)?;
        let size = self.b.build_int_add(units, usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        let bytes = self.b.build_int_mul(size, usize_ty.const_int(2, false), "").map_err(llvm_err)?;
        let wide = self.call(malloc, &[bytes.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let null = self.b.build_is_null(wide, "").map_err(llvm_err)?;
        let fill = self.block(f, "wide.fill");
        self.b.build_conditional_branch(null, done, fill).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let converted = self
            .call(convert, &[code_page.into(), flags.into(), ptr.into(), len32.into(), wide.into(), needed.into()])?
            .expect("MultiByteToWideChar returns a count")
            .into_int_value();
        let bad = self.b.build_int_compare(IntPredicate::EQ, converted, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let store = self.block(f, "wide.store");
        let free_wide = self.block(f, "wide.free");
        self.b.build_conditional_branch(bad, free_wide, store).map_err(llvm_err)?;
        self.b.position_at_end(free_wide);
        if let Some(error) = error {
            self.b.build_store(error, self.last_win32_error()?).map_err(llvm_err)?;
        }
        self.call(free, &[wide.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(store);
        let term = unsafe { self.b.build_in_bounds_gep(self.cx.i16_type(), wide, &[units], "") }.map_err(llvm_err)?;
        self.b.build_store(term, self.cx.i16_type().const_zero()).map_err(llvm_err)?;
        self.b.build_store(units_out, units).map_err(llvm_err)?;
        self.b.build_store(result, wide).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_load(ptr_ty, result, "wide.result").map_err(llvm_err).map(|v| v.into_pointer_value())
    }

    /// Converts `units` UTF-16 code units to a `malloc`ed UTF-8 buffer, storing the byte count in `bytes_out`.
    /// Returns a null pointer at run time when the units are not valid Unicode or the allocation fails.
    fn wide_to_utf8(
        &mut self,
        wide: PointerValue<'ctx>,
        units: IntValue<'ctx>,
        bytes_out: PointerValue<'ctx>,
    ) -> GenResult<PointerValue<'ctx>> {
        let (ptr_ty, usize_ty, i32_ty) = (self.ptr_ty, self.usize_ty, self.i32());
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let convert = libc(
            self.module,
            "WideCharToMultiByte",
            i32_ty.fn_type(
                &[
                    i32_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                    i32_ty.into(),
                    ptr_ty.into(),
                    ptr_ty.into(),
                ],
                false,
            ),
        );
        let f = self.b.get_insert_block().and_then(|b| b.get_parent()).expect("positioned in a function");
        let result = self.b.build_alloca(ptr_ty, "utf8.out").map_err(llvm_err)?;
        self.b.build_store(result, ptr_ty.const_null()).map_err(llvm_err)?;
        self.b.build_store(bytes_out, usize_ty.const_zero()).map_err(llvm_err)?;
        let (code_page, flags) = (i32_ty.const_int(65001, false), i32_ty.const_int(0x80, false));
        let units32 = self.b.build_int_truncate(units, i32_ty, "").map_err(llvm_err)?;
        let needed = self
            .call(
                convert,
                &[
                    code_page.into(),
                    flags.into(),
                    wide.into(),
                    units32.into(),
                    ptr_ty.const_null().into(),
                    i32_ty.const_zero().into(),
                    ptr_ty.const_null().into(),
                    ptr_ty.const_null().into(),
                ],
            )?
            .expect("WideCharToMultiByte returns a count")
            .into_int_value();
        let none = self.b.build_int_compare(IntPredicate::EQ, needed, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let alloc = self.block(f, "utf8.alloc");
        let done = self.block(f, "utf8.done");
        self.b.build_conditional_branch(none, done, alloc).map_err(llvm_err)?;
        self.b.position_at_end(alloc);
        let size = self.b.build_int_z_extend(needed, usize_ty, "").map_err(llvm_err)?;
        let bytes = self.call(malloc, &[size.into()])?.expect("malloc returns a pointer").into_pointer_value();
        let null = self.b.build_is_null(bytes, "").map_err(llvm_err)?;
        let fill = self.block(f, "utf8.fill");
        self.b.build_conditional_branch(null, done, fill).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let converted = self
            .call(
                convert,
                &[
                    code_page.into(),
                    flags.into(),
                    wide.into(),
                    units32.into(),
                    bytes.into(),
                    needed.into(),
                    ptr_ty.const_null().into(),
                    ptr_ty.const_null().into(),
                ],
            )?
            .expect("WideCharToMultiByte returns a count")
            .into_int_value();
        let bad = self.b.build_int_compare(IntPredicate::EQ, converted, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let store = self.block(f, "utf8.store");
        let free_bytes = self.block(f, "utf8.free");
        self.b.build_conditional_branch(bad, free_bytes, store).map_err(llvm_err)?;
        self.b.position_at_end(free_bytes);
        self.call(free, &[bytes.into()])?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(store);
        self.b.build_store(bytes_out, size).map_err(llvm_err)?;
        self.b.build_store(result, bytes).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.b.build_load(ptr_ty, result, "utf8.result").map_err(llvm_err).map(|v| v.into_pointer_value())
    }

    // ----- sockets and name resolution (`spec/io.md`, IO5-IO6) -------------------------------------------------
    //
    // The socket primitives report one result for every operation: `>= 0` is success (a descriptor, a byte count,
    // or zero), `-1` means the non-blocking call would block (or a connect is still in progress), and `-2` means
    // failure, with the system's code in the thread-local `carrot_rt_net_err`.

    /// The descriptor type of the platform: `SOCKET` is 64 bits on 64-bit Windows, `int` on Unix.
    fn fd_ty(&self) -> IntType<'ctx> {
        if self.windows { self.i64() } else { self.i32() }
    }

    /// The return type of the calls that report a byte count or `-1`: `int` on Windows and `ssize_t` on Unix.
    /// Declaring the real width matters: a 32-bit `-1` read as 64 bits would look like a byte count.
    fn count_ty(&self) -> IntType<'ctx> {
        if self.windows { self.i32() } else { self.i64() }
    }

    /// An integer widened to `i64` (by sign extension when it is narrower).
    fn widen_i64(&mut self, value: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        if value.get_type().get_bit_width() == 64 {
            Ok(value)
        } else {
            self.b.build_int_s_extend(value, self.i64(), "").map_err(llvm_err)
        }
    }

    /// An integer converted to `usize` without changing its value (supported targets have a 64-bit `usize`).
    fn widen_usize(&mut self, value: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let from = value.get_type().get_bit_width();
        let to = self.usize_ty.get_bit_width();
        if from == to {
            Ok(value)
        } else if from < to {
            self.b.build_int_z_extend(value, self.usize_ty, "").map_err(llvm_err)
        } else {
            self.b.build_int_truncate(value, self.usize_ty, "").map_err(llvm_err)
        }
    }

    /// The system code of the socket failure that just happened: `WSAGetLastError` on Windows, `errno` on Unix.
    /// It is stored in `@carrot_rt_net_err` so `__net_last_error` can report it.
    fn net_capture_error(&mut self) -> GenResult<IntValue<'ctx>> {
        let i32_ty = self.i32();
        let code = if self.windows {
            let get = libc(self.module, "WSAGetLastError", i32_ty.fn_type(&[], false));
            self.call(get, &[])?.expect("WSAGetLastError returns a code").into_int_value()
        } else {
            let at = self.errno_ptr()?;
            self.b.build_load(i32_ty, at, "errno").map_err(llvm_err)?.into_int_value()
        };
        let slot = self.module.get_global("carrot_rt_net_err").expect("the socket error slot exists");
        self.b.build_store(slot.as_pointer_value(), code).map_err(llvm_err)?;
        Ok(code)
    }

    /// The result of a socket operation whose raw outcome is `raw`: negative is a failure, which becomes `-1` when
    /// the system says to retry and `-2` otherwise; anything else passes through.
    fn net_result(&mut self, raw: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let i64_ty = self.i64();
        let raw = if raw.get_type().get_bit_width() < 64 {
            self.b.build_int_s_extend(raw, i64_ty, "net.raw").map_err(llvm_err)?
        } else {
            raw
        };
        let code = self.net_capture_error()?;
        let failed =
            self.b.build_int_compare(IntPredicate::SLT, raw, i64_ty.const_zero(), "net.failed").map_err(llvm_err)?;
        let mut retry = self
            .b
            .build_int_compare(
                IntPredicate::EQ,
                code,
                self.i32().const_int(u64::from(self.sys.retry_codes[0] as u32), false),
                "",
            )
            .map_err(llvm_err)?;
        for c in &self.sys.retry_codes[1..] {
            let same = self
                .b
                .build_int_compare(IntPredicate::EQ, code, self.i32().const_int(u64::from(*c as u32), false), "")
                .map_err(llvm_err)?;
            retry = self.b.build_or(retry, same, "").map_err(llvm_err)?;
        }
        let failure = self
            .b
            .build_select(retry, i64_ty.const_int(u64::MAX, true), i64_ty.const_int(u64::MAX - 1, true), "net.why")
            .map_err(llvm_err)?
            .into_int_value();
        Ok(self.b.build_select(failed, failure, raw, "net.out").map_err(llvm_err)?.into_int_value())
    }

    /// On Windows, Winsock must be started before the first socket call. `WSAStartup` is refcounted, so a
    /// concurrent second call is harmless; the flag only saves the repeated call.
    fn net_startup(&mut self) -> GenResult<()> {
        if !self.windows {
            return Ok(());
        }
        let i32_ty = self.i32();
        let started = self.module.get_global("carrot_rt_wsa").expect("the Winsock flag exists").as_pointer_value();
        let flag = self.b.build_load(i32_ty, started, "wsa.started").map_err(llvm_err)?.into_int_value();
        let done = self.block(self.current_function(), "wsa.done");
        let begin = self.block(self.current_function(), "wsa.begin");
        let is = self.b.build_int_compare(IntPredicate::NE, flag, i32_ty.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(is, done, begin).map_err(llvm_err)?;
        self.b.position_at_end(begin);
        let data = self.b.build_alloca(i32_ty.array_type(102), "wsa.data").map_err(llvm_err)?;
        let startup = libc(self.module, "WSAStartup", i32_ty.fn_type(&[i32_ty.into(), self.ptr_ty.into()], false));
        self.call(startup, &[i32_ty.const_int(0x202, false).into(), data.into()])?;
        self.b.build_store(started, i32_ty.const_int(1, false)).map_err(llvm_err)?;
        self.b.build_unconditional_branch(done).map_err(llvm_err)?;
        self.b.position_at_end(done);
        Ok(())
    }

    /// The function value of the current function, for the small helpers that need its blocks.
    fn current_function(&self) -> FunctionValue<'ctx> {
        self.b.get_insert_block().and_then(|b| b.get_parent()).expect("the builder is inside a function")
    }

    /// `resolve(host, len, port, out_sockaddr, passive) -> i64`: the requested IPv4 or IPv6 address of `host` as an OS
    /// `sockaddr` with the port filled in; returns its byte length on success. `host` with length 0 is the wildcard address for `bind`.
    fn net_resolve(&mut self) -> GenResult<FunctionValue<'ctx>> {
        let (i64_ty, ptr_ty, i32_ty) = (self.i64(), self.ptr_ty, self.i32());
        let params = [ptr_ty.into(), i64_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()];
        let f = self.function("carrot_rt_net_resolve", i64_ty.fn_type(&params, false));
        let (host, len, port, out, passive) = (
            Self::ptr_param(f, 0),
            Self::int_param(f, 1),
            Self::int_param(f, 2),
            Self::ptr_param(f, 3),
            Self::int_param(f, 4),
        );
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[self.usize_ty.into()], false));
        let free = libc(self.module, "free", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let hints =
            self.b.build_alloca(self.i8().array_type(self.sys.addrinfo_size as u32), "ai.hints").map_err(llvm_err)?;
        self.b
            .build_memset(hints, 8, self.i8().const_zero(), self.usize_ty.const_int(self.sys.addrinfo_size, false))
            .map_err(llvm_err)?;
        let ipv6 = self
            .b
            .build_int_compare(IntPredicate::UGE, port, i32_ty.const_int(65536, false), "resolve.v6")
            .map_err(llvm_err)?;
        let family_number = self
            .b
            .build_select(
                ipv6,
                i32_ty.const_int(self.af_inet6(), false),
                i32_ty.const_int(AF_INET as u64, false),
                "family",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let size = self
            .b
            .build_select(
                ipv6,
                self.usize_ty.const_int(SOCKADDR_V6_SIZE, false),
                self.usize_ty.const_int(SOCKADDR_SIZE, false),
                "size",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let family = self.offset(hints, self.usize_ty.const_int(self.sys.addrinfo_family_offset, false))?;
        self.b.build_store(family, family_number).map_err(llvm_err)?;
        let flags = self.offset(hints, self.usize_ty.const_int(ADDRINFO_FLAGS_OFFSET, false))?;
        let passive_flag = self
            .b
            .build_select(
                self.b.build_int_compare(IntPredicate::NE, passive, i32_ty.const_zero(), "").map_err(llvm_err)?,
                i32_ty.const_int(u64::from(AI_PASSIVE as u32), false),
                i32_ty.const_zero(),
                "ai.flags",
            )
            .map_err(llvm_err)?
            .into_int_value();
        self.b.build_store(flags, passive_flag).map_err(llvm_err)?;
        let result = self.b.build_alloca(ptr_ty, "ai.result").map_err(llvm_err)?;
        self.b.build_store(result, ptr_ty.const_null()).map_err(llvm_err)?;
        let named = self.block(f, "resolve.named");
        let resolved = self.block(f, "resolve.resolved");
        let missing =
            self.b.build_int_compare(IntPredicate::EQ, len, i64_ty.const_zero(), "wildcard").map_err(llvm_err)?;
        let host_slot = self.b.build_alloca(ptr_ty, "host.nul").map_err(llvm_err)?;
        self.b.build_store(host_slot, ptr_ty.const_null()).map_err(llvm_err)?;
        self.b.build_conditional_branch(missing, resolved, named).map_err(llvm_err)?;
        self.b.position_at_end(named);
        let nul = self.cstring_of(host, len, malloc)?;
        self.b.build_store(host_slot, nul).map_err(llvm_err)?;
        self.b.build_unconditional_branch(resolved).map_err(llvm_err)?;
        self.b.position_at_end(resolved);
        let node = self.b.build_load(ptr_ty, host_slot, "node").map_err(llvm_err)?.into_pointer_value();
        let getaddrinfo = libc(
            self.module,
            "getaddrinfo",
            i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
        );
        let code = self
            .call(getaddrinfo, &[node.into(), ptr_ty.const_null().into(), hints.into(), result.into()])?
            .expect("getaddrinfo returns a code")
            .into_int_value();
        let freeaddrinfo = libc(self.module, "freeaddrinfo", self.cx.void_type().fn_type(&[ptr_ty.into()], false));
        let bad =
            self.b.build_int_compare(IntPredicate::NE, code, i32_ty.const_zero(), "resolve.bad").map_err(llvm_err)?;
        let fail = self.block(f, "resolve.fail");
        let found = self.block(f, "resolve.found");
        self.b.build_conditional_branch(bad, fail, found).map_err(llvm_err)?;

        self.b.position_at_end(fail);
        let slot = self.module.get_global("carrot_rt_net_err").expect("the socket error slot exists");
        self.b.build_store(slot.as_pointer_value(), code).map_err(llvm_err)?;
        self.call(free, &[node.into()])?;
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;

        self.b.position_at_end(found);
        let first = self.b.build_load(ptr_ty, result, "ai.first").map_err(llvm_err)?.into_pointer_value();
        let empty = self.b.build_is_null(first, "ai.none").map_err(llvm_err)?;
        let none = self.block(f, "resolve.none");
        let copy = self.block(f, "resolve.copy");
        self.b.build_conditional_branch(empty, none, copy).map_err(llvm_err)?;
        self.b.position_at_end(none);
        let no_name: i32 = if self.windows { 11001 } else { -2 }; // WSAHOST_NOT_FOUND / EAI_NONAME
        self.b.build_store(slot.as_pointer_value(), i32_ty.const_int(no_name as u32 as u64, true)).map_err(llvm_err)?;
        self.call(free, &[node.into()])?;
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;

        self.b.position_at_end(copy);
        let addr_at = self.offset(first, self.usize_ty.const_int(self.sys.addrinfo_addr_offset, false))?;
        let addr = self.b.build_load(ptr_ty, addr_at, "ai.addr").map_err(llvm_err)?.into_pointer_value();
        self.b.build_memcpy(out, 1, addr, 1, size).map_err(llvm_err)?;
        // The port is in network byte order: the high byte first.
        let high = self
            .b
            .build_int_truncate(
                self.b.build_right_shift(port, i32_ty.const_int(8, false), false, "").map_err(llvm_err)?,
                self.i8(),
                "",
            )
            .map_err(llvm_err)?;
        let low = self.b.build_int_truncate(port, self.i8(), "").map_err(llvm_err)?;
        let high_at = self.offset(out, self.usize_ty.const_int(SOCKADDR_PORT_OFFSET, false))?;
        let low_at = self.offset(out, self.usize_ty.const_int(SOCKADDR_PORT_OFFSET + 1, false))?;
        self.b.build_store(high_at, high).map_err(llvm_err)?;
        self.b.build_store(low_at, low).map_err(llvm_err)?;
        self.call(freeaddrinfo, &[first.into()])?;
        self.call(free, &[node.into()])?;
        let result_len = self.widen_i64(size)?;
        self.b.build_return(Some(&result_len)).map_err(llvm_err)?;
        Ok(f)
    }

    fn af_inet6(&self) -> u64 {
        if self.windows {
            23
        } else if self.darwin {
            30
        } else {
            10
        }
    }

    /// The runtime's socket functions.
    fn net_functions(
        &mut self,
        string_push_str: FunctionValue<'ctx>,
        string_push_char: FunctionValue<'ctx>,
    ) -> GenResult<()> {
        let (i64_ty, ptr_ty, i32_ty) = (self.i64(), self.ptr_ty, self.i32());
        let void_ty = self.cx.void_type();
        let malloc = libc(self.module, "malloc", ptr_ty.fn_type(&[self.usize_ty.into()], false));
        let free = libc(self.module, "free", void_ty.fn_type(&[ptr_ty.into()], false));
        let fd_ty = self.fd_ty();

        let resolve = self.net_resolve()?;

        // `net_socket(kind)`: 1/2 select IPv4 stream/datagram, 3/4 select IPv6 stream/datagram.
        let f = self.function("carrot_rt_net_socket", i64_ty.fn_type(&[i32_ty.into()], false));
        let kind = Self::int_param(f, 0);
        self.net_startup()?;
        let socket = libc(self.module, "socket", fd_ty.fn_type(&[i32_ty.into(), i32_ty.into(), i32_ty.into()], false));
        let ipv6 = self
            .b
            .build_int_compare(IntPredicate::UGT, kind, i32_ty.const_int(2, false), "socket.v6")
            .map_err(llvm_err)?;
        let family = self
            .b
            .build_select(
                ipv6,
                i32_ty.const_int(self.af_inet6(), false),
                i32_ty.const_int(AF_INET as u64, false),
                "socket.family",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let low_bit = self.b.build_and(kind, i32_ty.const_int(1, false), "").map_err(llvm_err)?;
        let type_ = self
            .b
            .build_select(
                self.b.build_int_compare(IntPredicate::EQ, low_bit, i32_ty.const_zero(), "").map_err(llvm_err)?,
                i32_ty.const_int(u64::from(SOCK_DGRAM as u32), false),
                i32_ty.const_int(u64::from(SOCK_STREAM as u32), false),
                "sock.type",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let raw = self
            .call(socket, &[family.into(), type_.into(), i32_ty.const_zero().into()])?
            .expect("socket returns a descriptor")
            .into_int_value();
        let fd = self.widen_i64(raw)?;
        let failed =
            self.b.build_int_compare(IntPredicate::SLT, fd, i64_ty.const_zero(), "sock.failed").map_err(llvm_err)?;
        let fail = self.block(f, "sock.fail");
        let ok = self.block(f, "sock.ok");
        self.b.build_conditional_branch(failed, fail, ok).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.net_capture_error()?;
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;
        self.b.position_at_end(ok);
        // A wildcard IPv6 socket must have the same IPv6-only policy on every OS.
        let configure = self.block(f, "sock.v6only");
        let nonblock = self.block(f, "sock.nonblock");
        self.b.build_conditional_branch(ipv6, configure, nonblock).map_err(llvm_err)?;
        self.b.position_at_end(configure);
        let one = self.b.build_alloca(i32_ty, "one").map_err(llvm_err)?;
        self.b.build_store(one, i32_ty.const_int(1, false)).map_err(llvm_err)?;
        let set = libc(
            self.module,
            "setsockopt",
            i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()], false),
        );
        let opt = if self.windows || self.darwin { 27 } else { 26 };
        let rc = self
            .call(
                set,
                &[
                    fd.into(),
                    i32_ty.const_int(41, false).into(),
                    i32_ty.const_int(opt, false).into(),
                    one.into(),
                    i32_ty.const_int(4, false).into(),
                ],
            )?
            .expect("setsockopt returns a result")
            .into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::NE, rc, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let discard = self.block(f, "sock.close.failed");
        self.b.build_conditional_branch(failed, discard, nonblock).map_err(llvm_err)?;
        self.b.position_at_end(discard);
        self.net_capture_error()?;
        let close = libc(
            self.module,
            if self.windows { "closesocket" } else { "close" },
            i32_ty.fn_type(&[fd_ty.into()], false),
        );
        self.call(close, &[raw.into()])?;
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;
        self.b.position_at_end(nonblock);
        // Non-blocking is what makes a wait on the reactor possible.
        if self.windows {
            let on = self.b.build_alloca(i32_ty, "nonblock").map_err(llvm_err)?;
            self.b.build_store(on, i32_ty.const_int(1, false)).map_err(llvm_err)?;
            let ioctlsocket =
                libc(self.module, "ioctlsocket", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), ptr_ty.into()], false));
            self.call(ioctlsocket, &[raw.into(), i32_ty.const_int(FIONBIO as u32 as u64, true).into(), on.into()])?;
        } else {
            // The runtime's file primitives already declare `fcntl` with an `int` descriptor, so this uses the
            // same declaration and truncates the socket descriptor for it.
            let fcntl = libc(self.module, "fcntl", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], true));
            let small = self.b.build_int_truncate(fd, i32_ty, "fd32").map_err(llvm_err)?;
            let current = self
                .call(fcntl, &[small.into(), i32_ty.const_int(self.sys.f_getfl as u32 as u64, false).into()])?
                .expect("fcntl returns flags")
                .into_int_value();
            let flags = self
                .b
                .build_or(current, i32_ty.const_int(self.sys.o_nonblock as u32 as u64, false), "")
                .map_err(llvm_err)?;
            self.call(
                fcntl,
                &[small.into(), i32_ty.const_int(self.sys.f_setfl as u32 as u64, false).into(), flags.into()],
            )?;
            // A TCP socket takes `SO_REUSEADDR`, so a quick restart can bind a port a test just used. Windows
            // gives the option a different meaning (it permits hijacking), so it is not set there.
            let one = self.b.build_alloca(i32_ty, "reuse").map_err(llvm_err)?;
            self.b.build_store(one, i32_ty.const_int(1, false)).map_err(llvm_err)?;
            let setsockopt = libc(
                self.module,
                "setsockopt",
                i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()], false),
            );
            self.call(
                setsockopt,
                &[
                    fd.into(),
                    i32_ty.const_int(u64::from(self.sys.sol_socket as u32), false).into(),
                    i32_ty.const_int(u64::from(self.sys.so_reuseaddr as u32), false).into(),
                    one.into(),
                    i32_ty.const_int(4, false).into(),
                ],
            )?;
            // macOS has no `MSG_NOSIGNAL`: a write to a closed peer must not raise `SIGPIPE` on this socket.
            if self.darwin {
                self.call(
                    setsockopt,
                    &[
                        fd.into(),
                        i32_ty.const_int(u64::from(self.sys.sol_socket as u32), false).into(),
                        i32_ty.const_int(u64::from(SO_NOSIGPIPE_OPTION as u32), false).into(),
                        one.into(),
                        i32_ty.const_int(4, false).into(),
                    ],
                )?;
            }
        }
        self.b.build_return(Some(&fd)).map_err(llvm_err)?;

        // `net_bind(fd, host, len, port)`: `net_resolve` fills a `sockaddr_in`.
        let f = self.function(
            "carrot_rt_net_bind",
            i64_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into()], false),
        );
        let (fd, host, len, port) =
            (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2), Self::int_param(f, 3));
        let sockaddr =
            self.b.build_alloca(self.i8().array_type(SOCKADDR_V6_SIZE as u32), "sockaddr").map_err(llvm_err)?;
        let resolved = self
            .call(resolve, &[host.into(), len.into(), port.into(), sockaddr.into(), i32_ty.const_int(1, false).into()])?
            .expect("resolve returns a code")
            .into_int_value();
        let bad = self
            .b
            .build_int_compare(IntPredicate::SLT, resolved, i64_ty.const_zero(), "bind.resolve")
            .map_err(llvm_err)?;
        let fail = self.block(f, "bind.fail");
        let go = self.block(f, "bind.go");
        self.b.build_conditional_branch(bad, fail, go).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;
        self.b.position_at_end(go);
        let resolved_size = self.b.build_int_truncate(resolved, i32_ty, "addr.len").map_err(llvm_err)?;
        let bind = libc(self.module, "bind", i32_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i32_ty.into()], false));
        let raw = self
            .call(bind, &[fd.into(), sockaddr.into(), resolved_size.into()])?
            .expect("bind returns a code")
            .into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_listen(fd, backlog)`.
        let f = self.function("carrot_rt_net_listen", i64_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let (fd, backlog) = (Self::int_param(f, 0), Self::int_param(f, 1));
        let listen = libc(self.module, "listen", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let raw = self.call(listen, &[fd.into(), backlog.into()])?.expect("listen returns a code").into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_accept(fd)`: the new descriptor, or a retry code.
        let f = self.function("carrot_rt_net_accept", i64_ty.fn_type(&[i64_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let accept = libc(self.module, "accept", fd_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), ptr_ty.into()], false));
        let raw = self
            .call(accept, &[fd.into(), ptr_ty.const_null().into(), ptr_ty.const_null().into()])?
            .expect("accept returns a descriptor")
            .into_int_value();
        let raw = self.widen_i64(raw)?;
        let out = self.net_result(raw)?;
        let failed =
            self.b.build_int_compare(IntPredicate::SLT, out, i64_ty.const_zero(), "accept.failed").map_err(llvm_err)?;
        let fail = self.block(f, "accept.fail");
        let ok = self.block(f, "accept.ok");
        self.b.build_conditional_branch(failed, fail, ok).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&out)).map_err(llvm_err)?;
        self.b.position_at_end(ok);
        // The accepted descriptor inherits the listening socket's non-blocking mode on Linux but not on macOS or
        // Windows, so it is set again.
        if self.windows {
            let on = self.b.build_alloca(i32_ty, "nonblock").map_err(llvm_err)?;
            self.b.build_store(on, i32_ty.const_int(1, false)).map_err(llvm_err)?;
            let ioctlsocket =
                libc(self.module, "ioctlsocket", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), ptr_ty.into()], false));
            self.call(ioctlsocket, &[out.into(), i32_ty.const_int(FIONBIO as u32 as u64, true).into(), on.into()])?;
        } else {
            let fcntl = libc(self.module, "fcntl", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], true));
            let small = self.b.build_int_truncate(out, i32_ty, "fd32").map_err(llvm_err)?;
            let current = self
                .call(fcntl, &[small.into(), i32_ty.const_int(self.sys.f_getfl as u32 as u64, false).into()])?
                .expect("fcntl returns flags")
                .into_int_value();
            let flags = self
                .b
                .build_or(current, i32_ty.const_int(self.sys.o_nonblock as u32 as u64, false), "")
                .map_err(llvm_err)?;
            self.call(
                fcntl,
                &[small.into(), i32_ty.const_int(self.sys.f_setfl as u32 as u64, false).into(), flags.into()],
            )?;
        }
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_connect(fd, host, len, port)`.
        let f = self.function(
            "carrot_rt_net_connect",
            i64_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into()], false),
        );
        let (fd, host, len, port) =
            (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2), Self::int_param(f, 3));
        let sockaddr =
            self.b.build_alloca(self.i8().array_type(SOCKADDR_V6_SIZE as u32), "sockaddr").map_err(llvm_err)?;
        self.net_startup()?;
        let resolved = self
            .call(resolve, &[host.into(), len.into(), port.into(), sockaddr.into(), i32_ty.const_zero().into()])?
            .expect("resolve returns a code")
            .into_int_value();
        let bad = self
            .b
            .build_int_compare(IntPredicate::SLT, resolved, i64_ty.const_zero(), "connect.resolve")
            .map_err(llvm_err)?;
        let fail = self.block(f, "connect.fail");
        let go = self.block(f, "connect.go");
        self.b.build_conditional_branch(bad, fail, go).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;
        self.b.position_at_end(go);
        let resolved_size = self.b.build_int_truncate(resolved, i32_ty, "addr.len").map_err(llvm_err)?;
        let connect =
            libc(self.module, "connect", i32_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i32_ty.into()], false));
        let raw = self
            .call(connect, &[fd.into(), sockaddr.into(), resolved_size.into()])?
            .expect("connect returns a code")
            .into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_send(fd, data, len)`.
        let f =
            self.function("carrot_rt_net_send", i64_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into()], false));
        let (fd, data, len) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
        let send = libc(
            self.module,
            "send",
            self.count_ty().fn_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into()], false),
        );
        let raw = self
            .call(
                send,
                &[
                    fd.into(),
                    data.into(),
                    len.into(),
                    i32_ty.const_int(self.sys.msg_nosignal as u32 as u64, false).into(),
                ],
            )?
            .expect("send returns a count")
            .into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_send_to(fd, data, len, host, host_len, port)`.
        let f = self.function(
            "carrot_rt_net_send_to",
            i64_ty.fn_type(
                &[i64_ty.into(), ptr_ty.into(), i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into()],
                false,
            ),
        );
        let (fd, data, len, host, host_len, port) = (
            Self::int_param(f, 0),
            Self::ptr_param(f, 1),
            Self::int_param(f, 2),
            Self::ptr_param(f, 3),
            Self::int_param(f, 4),
            Self::int_param(f, 5),
        );
        let sockaddr =
            self.b.build_alloca(self.i8().array_type(SOCKADDR_V6_SIZE as u32), "sockaddr").map_err(llvm_err)?;
        let resolved = self
            .call(resolve, &[host.into(), host_len.into(), port.into(), sockaddr.into(), i32_ty.const_zero().into()])?
            .expect("resolve returns a code")
            .into_int_value();
        let bad = self
            .b
            .build_int_compare(IntPredicate::SLT, resolved, i64_ty.const_zero(), "sendto.resolve")
            .map_err(llvm_err)?;
        let fail = self.block(f, "sendto.fail");
        let go = self.block(f, "sendto.go");
        self.b.build_conditional_branch(bad, fail, go).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&i64_ty.const_int(u64::MAX - 1, true))).map_err(llvm_err)?;
        self.b.position_at_end(go);
        let resolved_size = self.b.build_int_truncate(resolved, i32_ty, "addr.len").map_err(llvm_err)?;
        let sendto = libc(
            self.module,
            "sendto",
            self.count_ty().fn_type(
                &[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()],
                false,
            ),
        );
        let raw = self
            .call(
                sendto,
                &[
                    fd.into(),
                    data.into(),
                    len.into(),
                    i32_ty.const_int(self.sys.msg_nosignal as u32 as u64, false).into(),
                    sockaddr.into(),
                    resolved_size.into(),
                ],
            )?
            .expect("sendto returns a count")
            .into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_recv(fd, out: *List<u8>, max)` and `net_recv_from`: append what arrived, like `file_read`.
        for (name, with_peer, with_addr) in [
            ("carrot_rt_net_recv", false, false),
            ("carrot_rt_net_recv_from", true, false),
            ("carrot_rt_net_recv_from_addr", true, true),
        ] {
            let mut params = vec![i64_ty.into(), ptr_ty.into(), i64_ty.into()];
            if with_addr {
                params.push(ptr_ty.into());
            }
            let f = self.function(name, i64_ty.fn_type(&params, false));
            let (fd, out, max) = (Self::int_param(f, 0), Self::ptr_param(f, 1), Self::int_param(f, 2));
            let ptr_field = self.b.build_struct_gep(self.string_ty, out, 0, "list.ptr").map_err(llvm_err)?;
            let len_field = self.b.build_struct_gep(self.string_ty, out, 1, "list.len").map_err(llvm_err)?;
            let cap_field = self.b.build_struct_gep(self.string_ty, out, 2, "list.cap").map_err(llvm_err)?;
            let zero = i64_ty.const_zero();
            let empty = self.b.build_int_compare(IntPredicate::EQ, max, zero, "empty").map_err(llvm_err)?;
            let check = self.block(f, "recv.check");
            let none = self.block(f, "recv.none");
            if with_addr {
                self.b.build_unconditional_branch(check).map_err(llvm_err)?;
            } else {
                self.b.build_conditional_branch(empty, none, check).map_err(llvm_err)?;
            }
            self.b.position_at_end(none);
            self.b.build_return(Some(&zero)).map_err(llvm_err)?;

            self.b.position_at_end(check);
            let len = self.b.build_load(self.usize_ty, len_field, "len").map_err(llvm_err)?.into_int_value();
            let cap = self.b.build_load(self.usize_ty, cap_field, "cap").map_err(llvm_err)?.into_int_value();
            let max_usize = self.widen_usize(max)?;
            let needed = self.b.build_int_add(len, max_usize, "needed").map_err(llvm_err)?;
            let full = self.b.build_int_compare(IntPredicate::ULT, cap, needed, "full").map_err(llvm_err)?;
            let grow = self.block(f, "recv.grow");
            let read = self.block(f, "recv.read");
            self.b.build_conditional_branch(full, grow, read).map_err(llvm_err)?;

            self.b.position_at_end(grow);
            let doubled = self.b.build_int_mul(cap, self.usize_ty.const_int(2, false), "doubled").map_err(llvm_err)?;
            let wide = self
                .b
                .build_select(
                    self.b.build_int_compare(IntPredicate::ULT, doubled, needed, "").map_err(llvm_err)?,
                    needed,
                    doubled,
                    "cap",
                )
                .map_err(llvm_err)?
                .into_int_value();
            let grown = self
                .b
                .build_select(
                    self.b
                        .build_int_compare(IntPredicate::ULT, wide, self.usize_ty.const_int(4, false), "")
                        .map_err(llvm_err)?,
                    self.usize_ty.const_int(4, false),
                    wide,
                    "cap",
                )
                .map_err(llvm_err)?
                .into_int_value();
            let data = self.b.build_load(ptr_ty, ptr_field, "ptr").map_err(llvm_err)?.into_pointer_value();
            let fresh = self.call_rt_realloc(data, grown)?;
            self.b.build_store(ptr_field, fresh).map_err(llvm_err)?;
            self.b.build_store(cap_field, grown).map_err(llvm_err)?;
            self.b.build_unconditional_branch(read).map_err(llvm_err)?;

            self.b.position_at_end(read);
            let len = self.b.build_load(self.usize_ty, len_field, "len").map_err(llvm_err)?.into_int_value();
            let data = self.b.build_load(ptr_ty, ptr_field, "ptr").map_err(llvm_err)?.into_pointer_value();
            let dest = self.offset(data, len)?;
            let dest = if with_addr {
                // Even a zero-length receive consumes one datagram and reports its sender.
                let dummy = self.b.build_alloca(self.i8(), "empty.datagram").map_err(llvm_err)?;
                self.b.build_select(empty, dummy, dest, "recv.dest").map_err(llvm_err)?.into_pointer_value()
            } else {
                dest
            };
            // With an empty queue, macOS answers a zero-length receive with 0 and no sender, not `EWOULDBLOCK`. Ask
            // for one byte, into the dummy, and report none below. Windows waits, and fails a truncated datagram.
            let one_for_none = with_addr && !self.windows;
            let max = if one_for_none {
                let one = i64_ty.const_int(1, false);
                self.b.build_select(empty, one, max, "recv.max").map_err(llvm_err)?.into_int_value()
            } else {
                max
            };
            let raw = if with_peer {
                let addr = if with_addr {
                    Self::ptr_param(f, 3)
                } else {
                    self.b.build_alloca(self.i8().array_type(SOCKADDR_SIZE as u32), "peer.addr").map_err(llvm_err)?
                };
                let addr_len = self.b.build_alloca(i32_ty, "peer.len").map_err(llvm_err)?;
                self.b
                    .build_store(
                        addr_len,
                        i32_ty.const_int(if with_addr { SOCKADDR_V6_SIZE } else { SOCKADDR_SIZE }, false),
                    )
                    .map_err(llvm_err)?;
                let recvfrom = libc(
                    self.module,
                    "recvfrom",
                    self.count_ty().fn_type(
                        &[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into()],
                        false,
                    ),
                );
                let raw = self
                    .call(
                        recvfrom,
                        &[fd.into(), dest.into(), max.into(), i32_ty.const_zero().into(), addr.into(), addr_len.into()],
                    )?
                    .expect("recvfrom returns a count")
                    .into_int_value();
                if with_addr {
                    let returned = self.b.build_load(i32_ty, addr_len, "returned").map_err(llvm_err)?.into_int_value();
                    let tag = self.offset(addr, self.usize_ty.const_int(SOCKADDR_STORAGE_BYTES - 1, false))?;
                    self.b
                        .build_store(tag, self.b.build_int_truncate(returned, self.i8(), "").map_err(llvm_err)?)
                        .map_err(llvm_err)?;
                } else {
                    // Pack the sender: bits 0-31 the address in big-endian order, bits 32-63 the port.
                    let peer_slot = self.module.get_global("carrot_rt_net_peer").expect("the peer slot exists");
                    let packed = self.pack_address(addr)?;
                    self.b.build_store(peer_slot.as_pointer_value(), packed).map_err(llvm_err)?;
                }
                raw
            } else {
                let recv = libc(
                    self.module,
                    "recv",
                    self.count_ty().fn_type(&[i64_ty.into(), ptr_ty.into(), i64_ty.into(), i32_ty.into()], false),
                );
                self.call(recv, &[fd.into(), dest.into(), max.into(), i32_ty.const_zero().into()])?
                    .expect("recv returns a count")
                    .into_int_value()
            };
            let raw = if one_for_none {
                let none = raw.get_type().const_zero();
                let got = self.b.build_int_compare(IntPredicate::SGT, raw, none, "").map_err(llvm_err)?;
                let drop = self.b.build_and(empty, got, "recv.dropped").map_err(llvm_err)?;
                self.b.build_select(drop, none, raw, "recv.count").map_err(llvm_err)?.into_int_value()
            } else {
                raw
            };
            let out_code = self.net_result(raw)?;
            let failed =
                self.b.build_int_compare(IntPredicate::SLT, out_code, zero, "recv.failed").map_err(llvm_err)?;
            let fail = self.block(f, "recv.fail");
            let done = self.block(f, "recv.done");
            self.b.build_conditional_branch(failed, fail, done).map_err(llvm_err)?;
            self.b.position_at_end(fail);
            self.b.build_return(Some(&out_code)).map_err(llvm_err)?;
            self.b.position_at_end(done);
            let count = self.b.build_int_truncate(out_code, self.usize_ty, "count").map_err(llvm_err)?;
            let next = self.b.build_int_add(len, count, "next").map_err(llvm_err)?;
            self.b.build_store(len_field, next).map_err(llvm_err)?;
            self.b.build_return(Some(&out_code)).map_err(llvm_err)?;
        }

        // `net_close(fd)`.
        let f = self.function("carrot_rt_net_close", i64_ty.fn_type(&[i64_ty.into()], false));
        let fd = Self::int_param(f, 0);
        // The runtime already declares the Unix `close` for the file primitives, with an `int` descriptor; the
        // socket descriptor is truncated for it. Windows closes a socket with its own call.
        let raw = if self.windows {
            let close = libc(self.module, "closesocket", i32_ty.fn_type(&[i64_ty.into()], false));
            self.call(close, &[fd.into()])?.expect("closesocket returns a code").into_int_value()
        } else {
            let close = platform::close(self.cx, self.module, self.windows)?;
            let small = self.b.build_int_truncate(fd, i32_ty, "fd32").map_err(llvm_err)?;
            self.call(close, &[small.into()])?.expect("close returns a code").into_int_value()
        };
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_shutdown(fd, how)`: 1 is the read side, 2 the write side, and 3 both.
        let f = self.function("carrot_rt_net_shutdown", i64_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let (fd, how) = (Self::int_param(f, 0), Self::int_param(f, 1));
        let shut = self
            .b
            .build_select(
                self.b.build_int_compare(IntPredicate::EQ, how, i32_ty.const_int(1, false), "").map_err(llvm_err)?,
                i32_ty.const_zero(),
                self.b
                    .build_select(
                        self.b
                            .build_int_compare(IntPredicate::EQ, how, i32_ty.const_int(2, false), "")
                            .map_err(llvm_err)?,
                        i32_ty.const_int(1, false),
                        i32_ty.const_int(2, false),
                        "",
                    )
                    .map_err(llvm_err)?
                    .into_int_value(),
                "shut.how",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let shutdown = libc(self.module, "shutdown", i32_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let raw = self.call(shutdown, &[fd.into(), shut.into()])?.expect("shutdown returns a code").into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_error(fd)`: `SO_ERROR`, the error a completed non-blocking connect reports.
        let f = self.function("carrot_rt_net_error", i32_ty.fn_type(&[i64_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let value = self.b.build_alloca(i32_ty, "so.error").map_err(llvm_err)?;
        let length = self.b.build_alloca(i32_ty, "so.len").map_err(llvm_err)?;
        self.b.build_store(value, i32_ty.const_zero()).map_err(llvm_err)?;
        self.b.build_store(length, i32_ty.const_int(4, false)).map_err(llvm_err)?;
        let getsockopt = libc(
            self.module,
            "getsockopt",
            i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
        );
        self.call(
            getsockopt,
            &[
                fd.into(),
                i32_ty.const_int(u64::from(self.sys.sol_socket as u32), false).into(),
                i32_ty.const_int(u64::from(self.sys.so_error as u32), false).into(),
                value.into(),
                length.into(),
            ],
        )?;
        let code = self.b.build_load(i32_ty, value, "so.error").map_err(llvm_err)?.into_int_value();
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        // `net_set_nodelay(fd, on)`.
        let f = self.function("carrot_rt_net_set_nodelay", i64_ty.fn_type(&[i64_ty.into(), i32_ty.into()], false));
        let (fd, on) = (Self::int_param(f, 0), Self::int_param(f, 1));
        let setsockopt = libc(
            self.module,
            "setsockopt",
            i32_ty.fn_type(&[i64_ty.into(), i32_ty.into(), i32_ty.into(), ptr_ty.into(), i32_ty.into()], false),
        );
        let option = self.b.build_alloca(i32_ty, "nodelay").map_err(llvm_err)?;
        self.b.build_store(option, on).map_err(llvm_err)?;
        let raw = self
            .call(
                setsockopt,
                &[
                    fd.into(),
                    i32_ty.const_int(u64::from(IPPROTO_TCP as u32), false).into(),
                    i32_ty.const_int(u64::from(self.sys.tcp_nodelay as u32), false).into(),
                    option.into(),
                    i32_ty.const_int(4, false).into(),
                ],
            )?
            .expect("setsockopt returns a code")
            .into_int_value();
        let out = self.net_result(raw)?;
        self.b.build_return(Some(&out)).map_err(llvm_err)?;

        // `net_local_addr(fd)` and `net_peer_addr(fd)`: the packed address, or -1.
        for (name, peer) in [("carrot_rt_net_local_addr", false), ("carrot_rt_net_peer_addr", true)] {
            let f = self.function(name, i64_ty.fn_type(&[i64_ty.into()], false));
            let fd = Self::int_param(f, 0);
            let addr = self.b.build_alloca(self.i8().array_type(SOCKADDR_SIZE as u32), "addr").map_err(llvm_err)?;
            let length = self.b.build_alloca(i32_ty, "addr.len").map_err(llvm_err)?;
            self.b.build_store(length, i32_ty.const_int(SOCKADDR_SIZE, false)).map_err(llvm_err)?;
            let call_name = if peer { "getpeername" } else { "getsockname" };
            let get =
                libc(self.module, call_name, i32_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), ptr_ty.into()], false));
            let raw = self
                .call(get, &[fd.into(), addr.into(), length.into()])?
                .expect("the address call returns a code")
                .into_int_value();
            let bad = self
                .b
                .build_int_compare(IntPredicate::SLT, raw, i32_ty.const_zero(), "addr.failed")
                .map_err(llvm_err)?;
            let fail = self.block(f, "addr.fail");
            let ok = self.block(f, "addr.ok");
            self.b.build_conditional_branch(bad, fail, ok).map_err(llvm_err)?;
            self.b.position_at_end(fail);
            self.b.build_return(Some(&i64_ty.const_int(u64::MAX, true))).map_err(llvm_err)?;
            self.b.position_at_end(ok);
            let packed = self.pack_address(addr)?;
            self.b.build_return(Some(&packed)).map_err(llvm_err)?;
        }

        // The socket family-specific sockaddr is returned in caller-owned storage, never a TLS scratch slot.
        let f =
            self.function("carrot_rt_net_name", i64_ty.fn_type(&[i64_ty.into(), i32_ty.into(), ptr_ty.into()], false));
        let fd = Self::int_param(f, 0);
        let out = Self::ptr_param(f, 2);
        let length = self.b.build_alloca(i32_ty, "addr.len").map_err(llvm_err)?;
        self.b.build_store(length, i32_ty.const_int(SOCKADDR_V6_SIZE, false)).map_err(llvm_err)?;
        let peer = self
            .b
            .build_int_compare(IntPredicate::NE, Self::int_param(f, 1), i32_ty.const_zero(), "")
            .map_err(llvm_err)?;
        let local = self.block(f, "get.local");
        let remote = self.block(f, "get.peer");
        self.b.build_conditional_branch(peer, remote, local).map_err(llvm_err)?;
        for (block, name) in [(local, "getsockname"), (remote, "getpeername")] {
            self.b.position_at_end(block);
            let get = libc(self.module, name, i32_ty.fn_type(&[i64_ty.into(), ptr_ty.into(), ptr_ty.into()], false));
            let rc = self
                .call(get, &[fd.into(), out.into(), length.into()])?
                .expect("socket name returns code")
                .into_int_value();
            let result = self.net_result(rc)?;
            let returned = self.b.build_load(i32_ty, length, "returned").map_err(llvm_err)?.into_int_value();
            let tag = self.offset(out, self.usize_ty.const_int(SOCKADDR_STORAGE_BYTES - 1, false))?;
            self.b
                .build_store(tag, self.b.build_int_truncate(returned, self.i8(), "").map_err(llvm_err)?)
                .map_err(llvm_err)?;
            self.b.build_return(Some(&result)).map_err(llvm_err)?;
        }

        // `net_last_peer()` and `net_last_error()`.
        let _f = self.function("carrot_rt_net_last_peer", i64_ty.fn_type(&[], false));
        let slot = self.module.get_global("carrot_rt_net_peer").expect("the peer slot exists");
        let peer = self.b.build_load(i64_ty, slot.as_pointer_value(), "peer").map_err(llvm_err)?.into_int_value();
        self.b.build_return(Some(&peer)).map_err(llvm_err)?;
        let _f = self.function("carrot_rt_net_last_error", i32_ty.fn_type(&[], false));
        let slot = self.module.get_global("carrot_rt_net_err").expect("the socket error slot exists");
        let code = self.b.build_load(i32_ty, slot.as_pointer_value(), "net.err").map_err(llvm_err)?.into_int_value();
        self.b.build_return(Some(&code)).map_err(llvm_err)?;

        // `dns_lookup(host, len, out: *String) -> i32`: one numeric IPv4/IPv6 line per address, `0` or the resolver's
        // code. The caller runs it on the helper pool, so a slow resolver never holds a scheduler worker.
        let f = self
            .function("carrot_rt_dns_lookup", i32_ty.fn_type(&[ptr_ty.into(), i64_ty.into(), ptr_ty.into()], false));
        let (host, len, out) = (Self::ptr_param(f, 0), Self::int_param(f, 1), Self::ptr_param(f, 2));
        self.net_startup()?;
        let hints =
            self.b.build_alloca(self.i8().array_type(self.sys.addrinfo_size as u32), "dns.hints").map_err(llvm_err)?;
        self.b
            .build_memset(hints, 8, self.i8().const_zero(), self.usize_ty.const_int(self.sys.addrinfo_size, false))
            .map_err(llvm_err)?;
        let socktype = self.offset(hints, self.usize_ty.const_int(8, false))?;
        self.b.build_store(socktype, i32_ty.const_int(SOCK_STREAM as u64, false)).map_err(llvm_err)?;
        let text = self.b.build_alloca(self.i8().array_type(48), "dns.text").map_err(llvm_err)?;
        let zone = self.b.build_alloca(self.i8().array_type(16), "dns.zone").map_err(llvm_err)?;
        let node = self.cstring_of(host, len, malloc)?;
        let head = self.b.build_alloca(ptr_ty, "dns.head").map_err(llvm_err)?;
        let cursor = self.b.build_alloca(ptr_ty, "dns.cursor").map_err(llvm_err)?;
        self.b.build_store(head, ptr_ty.const_null()).map_err(llvm_err)?;
        let getaddrinfo = libc(
            self.module,
            "getaddrinfo",
            i32_ty.fn_type(&[ptr_ty.into(), ptr_ty.into(), ptr_ty.into(), ptr_ty.into()], false),
        );
        let code = self
            .call(getaddrinfo, &[node.into(), ptr_ty.const_null().into(), hints.into(), head.into()])?
            .expect("getaddrinfo returns a code")
            .into_int_value();
        self.call(free, &[node.into()])?;
        let freeaddrinfo = libc(self.module, "freeaddrinfo", void_ty.fn_type(&[ptr_ty.into()], false));
        let list = self.b.build_load(ptr_ty, head, "dns.list").map_err(llvm_err)?.into_pointer_value();
        self.b.build_store(cursor, list).map_err(llvm_err)?;
        let bad = self.b.build_int_compare(IntPredicate::NE, code, i32_ty.const_zero(), "dns.bad").map_err(llvm_err)?;
        let fail = self.block(f, "dns.fail");
        let walk = self.block(f, "dns.walk");
        let next = self.block(f, "dns.next");
        let done = self.block(f, "dns.done");
        self.b.build_conditional_branch(bad, fail, walk).map_err(llvm_err)?;
        self.b.position_at_end(fail);
        self.b.build_return(Some(&code)).map_err(llvm_err)?;
        self.b.position_at_end(walk);
        let entry = self.b.build_load(ptr_ty, cursor, "dns.entry").map_err(llvm_err)?.into_pointer_value();
        let at_end = self.b.build_is_null(entry, "dns.end").map_err(llvm_err)?;
        self.b.build_conditional_branch(at_end, done, next).map_err(llvm_err)?;
        self.b.position_at_end(next);
        let addr_at = self.offset(entry, self.usize_ty.const_int(self.sys.addrinfo_addr_offset, false))?;
        let addr = self.b.build_load(ptr_ty, addr_at, "dns.addr").map_err(llvm_err)?.into_pointer_value();
        let family_at = self.offset(entry, self.usize_ty.const_int(self.sys.addrinfo_family_offset, false))?;
        let family = self.b.build_load(i32_ty, family_at, "family").map_err(llvm_err)?.into_int_value();
        let v6 = self
            .b
            .build_int_compare(IntPredicate::EQ, family, i32_ty.const_int(self.af_inet6(), false), "v6")
            .map_err(llvm_err)?;
        let v4 = self
            .b
            .build_int_compare(IntPredicate::EQ, family, i32_ty.const_int(AF_INET as u64, false), "v4")
            .map_err(llvm_err)?;
        let known = self.b.build_or(v4, v6, "internet").map_err(llvm_err)?;
        let convert = self.block(f, "dns.convert");
        let advance = self.block(f, "dns.advance");
        self.b.build_conditional_branch(known, convert, advance).map_err(llvm_err)?;
        self.b.position_at_end(convert);
        let offset = self
            .b
            .build_select(
                v6,
                self.usize_ty.const_int(8, false),
                self.usize_ty.const_int(SOCKADDR_ADDR_OFFSET, false),
                "",
            )
            .map_err(llvm_err)?
            .into_int_value();
        let in_addr = self.offset(addr, offset)?;
        let capacity_ty = if self.windows { self.usize_ty } else { i32_ty };
        let inet = libc(
            self.module,
            "inet_ntop",
            ptr_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), ptr_ty.into(), capacity_ty.into()], false),
        );
        let converted = self
            .call(inet, &[family.into(), in_addr.into(), text.into(), capacity_ty.const_int(48, false).into()])?
            .expect("inet_ntop returns pointer")
            .into_pointer_value();
        let valid = self.b.build_is_not_null(converted, "").map_err(llvm_err)?;
        let append = self.block(f, "dns.append");
        self.b.build_conditional_branch(valid, append, advance).map_err(llvm_err)?;
        self.b.position_at_end(append);
        let strlen = platform::strlen(self.cx, self.module, self.usize_ty);
        let text_len = self.call(strlen, &[text.into()])?.expect("strlen returns a size").into_int_value();
        self.call(string_push_str, &[out.into(), text.into(), text_len.into()])?;
        let scoped = self.block(f, "dns.scoped");
        let newline = self.block(f, "dns.newline");
        self.b.build_conditional_branch(v6, scoped, newline).map_err(llvm_err)?;
        self.b.position_at_end(scoped);
        let scope_at = self.offset(addr, self.usize_ty.const_int(24, false))?;
        let scope = self.b.build_load(i32_ty, scope_at, "scope").map_err(llvm_err)?.into_int_value();
        let has_scope = self.b.build_int_compare(IntPredicate::NE, scope, i32_ty.const_zero(), "").map_err(llvm_err)?;
        let write_scope = self.block(f, "dns.zone");
        self.b.build_conditional_branch(has_scope, write_scope, newline).map_err(llvm_err)?;
        self.b.position_at_end(write_scope);
        let snprintf =
            libc(self.module, "snprintf", i32_ty.fn_type(&[ptr_ty.into(), self.usize_ty.into(), ptr_ty.into()], true));
        let fmt = self.bytes(b"%%%u\0");
        self.call(snprintf, &[zone.into(), self.usize_ty.const_int(16, false).into(), fmt.into(), scope.into()])?;
        let zone_len = self.call(strlen, &[zone.into()])?.unwrap().into_int_value();
        self.call(string_push_str, &[out.into(), zone.into(), zone_len.into()])?;
        self.b.build_unconditional_branch(newline).map_err(llvm_err)?;
        self.b.position_at_end(newline);
        self.call(string_push_char, &[out.into(), i32_ty.const_int(10, false).into()])?;
        self.b.build_unconditional_branch(advance).map_err(llvm_err)?;
        self.b.position_at_end(advance);
        let next_at = self.offset(entry, self.usize_ty.const_int(self.sys.addrinfo_next_offset, false))?;
        let following = self.b.build_load(ptr_ty, next_at, "dns.next").map_err(llvm_err)?.into_pointer_value();
        self.b.build_store(cursor, following).map_err(llvm_err)?;
        self.b.build_unconditional_branch(walk).map_err(llvm_err)?;
        self.b.position_at_end(done);
        self.call(freeaddrinfo, &[list.into()])?;
        self.b.build_return(Some(&i32_ty.const_zero())).map_err(llvm_err)?;
        Ok(())
    }

    /// The packed form of a `sockaddr_in`: bits 0-31 the address in big-endian order (`a<<24 | b<<16 | c<<8 | d`)
    /// and bits 32-63 the port.
    fn pack_address(&mut self, addr: PointerValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let i8_ty = self.i8();
        let i64_ty = self.i64();
        let mut value = i64_ty.const_zero();
        for i in 0..4u64 {
            let at = self.offset(addr, self.usize_ty.const_int(SOCKADDR_ADDR_OFFSET + i, false))?;
            let byte = self.b.build_load(i8_ty, at, "").map_err(llvm_err)?.into_int_value();
            let byte = self.b.build_int_z_extend(byte, i64_ty, "").map_err(llvm_err)?;
            let shift = i64_ty.const_int((3 - i) * 8, false);
            let shifted = self.b.build_left_shift(byte, shift, "").map_err(llvm_err)?;
            value = self.b.build_or(value, shifted, "").map_err(llvm_err)?;
        }
        let high_at = self.offset(addr, self.usize_ty.const_int(SOCKADDR_PORT_OFFSET, false))?;
        let low_at = self.offset(addr, self.usize_ty.const_int(SOCKADDR_PORT_OFFSET + 1, false))?;
        let high = self.b.build_load(i8_ty, high_at, "").map_err(llvm_err)?.into_int_value();
        let low = self.b.build_load(i8_ty, low_at, "").map_err(llvm_err)?.into_int_value();
        let high = self.b.build_int_z_extend(high, i64_ty, "").map_err(llvm_err)?;
        let low = self.b.build_int_z_extend(low, i64_ty, "").map_err(llvm_err)?;
        let port = self
            .b
            .build_int_add(self.b.build_left_shift(high, i64_ty.const_int(8, false), "").map_err(llvm_err)?, low, "")
            .map_err(llvm_err)?;
        self.b
            .build_int_add(value, self.b.build_left_shift(port, i64_ty.const_int(32, false), "").map_err(llvm_err)?, "")
            .map_err(llvm_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "cranelift")]
    #[test]
    fn aot_process_support_uses_darwin_libc_and_stack_guard() {
        use carrot_tir::target::Target;
        use inkwell::GlobalVisibility;
        use inkwell::targets::TargetTriple;
        use inkwell::values::AnyValue;

        for triple in ["x86_64-apple-darwin", "aarch64-apple-darwin"] {
            let cx = Context::create();
            let module = cx.create_module("darwin-process-support");
            module.set_triple(&TargetTriple::create(triple));
            let word = cx.i64_type();
            generate_aot_process_support(&cx, &module, word, Target::parse(triple).unwrap()).unwrap();
            module.verify().unwrap();
            let write = module.get_function("write").unwrap();
            let ptr = cx.ptr_type(AddressSpace::default());
            assert_eq!(write.get_type(), word.fn_type(&[cx.i32_type().into(), ptr.into(), word.into()], false));
            assert!(module.get_function("pthread_getattr_np").is_none());
            assert!(module.get_function("_write").is_none());
            let guard = module.get_function(crate::runtime_abi::INSTALL_STACK_GUARD.name).unwrap();
            let ir = guard.print_to_string().to_string();
            assert!(ir.contains("@pthread_get_stackaddr_np(") && ir.contains("@pthread_get_stacksize_np("), "{ir}");
            assert!(ir.contains("@sigaction(i32 10,"), "Darwin guard must also install SIGBUS: {ir}");
            assert_eq!(guard.get_linkage(), Linkage::External);
            assert_eq!(guard.as_global_value().get_visibility(), GlobalVisibility::Hidden);
        }
    }

    #[test]
    #[cfg(feature = "cranelift")]
    fn windows_canonical_process_support_uses_crt_and_stack_guard_without_frame_capture() {
        let cx = Context::create();
        let module = cx.create_module("canonical-windows-support");
        module.set_triple(&inkwell::targets::TargetTriple::create("x86_64-pc-windows-msvc"));
        generate_aot_process_support(
            &cx,
            &module,
            cx.i64_type(),
            carrot_tir::target::Target::parse("x86_64-pc-windows-msvc").unwrap(),
        )
        .unwrap();
        module.verify().unwrap();
        for name in [
            "_write",
            "_setmode",
            "_isatty",
            "atexit",
            "_set_abort_behavior",
            "SetThreadStackGuarantee",
            "AddVectoredExceptionHandler",
            "carrot_rt_panic_ctx",
            "carrot_rt_panic_bounds",
        ] {
            assert!(module.get_function(name).is_some(), "missing {name}");
        }
        for unsupported in ["RtlCaptureStackBackTrace", "carrot_rt_frame_info", "backtrace", "write", "sigaction"] {
            assert!(module.get_function(unsupported).is_none(), "unexpected {unsupported}");
        }
    }

    #[test]
    fn apple_libraries_write_without_exit_hooks() {
        use inkwell::values::AnyValue;

        for triple in ["aarch64-apple-darwin", "x86_64-apple-darwin", "arm64-apple-ios15.0"] {
            let cx = Context::create();
            let module = cx.create_module("library");
            module.set_triple(&inkwell::targets::TargetTriple::create(triple));
            let size = cx.i64_type();
            let ptr = cx.ptr_type(AddressSpace::default());
            let string = cx.struct_type(&[ptr.into(), size.into(), size.into()], false);
            generate(&cx, &module, size, string, false, true, !triple.starts_with("x86"), false, false).unwrap();
            define_library_init(&cx, &module, None).unwrap();
            module.verify().unwrap();
            let ir = module.print_to_string().to_string();
            assert!(!ir.contains("llvm.global_dtors"));
            let write = module.get_function("carrot_rt_out_write").unwrap().print_to_string().to_string();
            assert!(write.contains("@carrot_rt_out_direct"), "{write}");
            let init = module.get_function("carrot.library_init").unwrap().print_to_string().to_string();
            assert!(init.contains("store i1 true, ptr @carrot_rt_out_direct") && !init.contains("atexit"), "{init}");
        }
    }

    #[test]
    fn process_io_is_owned_by_runtime_and_called_before_entry_local_hooks() {
        use inkwell::values::AnyValue;

        for windows in [false, true] {
            for sanitized in [false, true] {
                let cx = Context::create();
                let module = cx.create_module("process-test");
                let i32_ty = cx.i32_type();
                let ptr = cx.ptr_type(AddressSpace::default());
                let line = cx.bool_type();
                module.add_global(i32_ty, None, "carrot_rt_argc");
                module.add_global(ptr, None, "carrot_rt_argv");
                module.add_global(line, None, "carrot_rt_out_line_buffered");
                let void = cx.void_type().fn_type(&[], false);
                for name in [
                    "carrot_rt_flush_locked",
                    "carrot_rt_prof_flush",
                    "carrot_rt_cpu_prof_stop",
                    "carrot_rt_cpu_prof_start",
                    "carrot_rt_install_stack_guard",
                ] {
                    module.add_function(name, void, None);
                }
                define_prepare_process_io(&cx, &cx.create_builder(), &module, cx.i64_type(), windows).unwrap();
                let setup = module.get_function(crate::runtime_abi::PREPARE_PROCESS_IO.name).unwrap();
                assert_eq!(setup.get_linkage(), Linkage::Internal);
                assert_eq!(setup.get_type(), cx.void_type().fn_type(&[i32_ty.into(), ptr.into()], false));
                let io = setup.print_to_string().to_string();
                assert!(io.contains("@carrot_rt_argc") && io.contains("@carrot_rt_argv"), "{io}");
                assert!(io.contains("@carrot_rt_out_line_buffered"), "{io}");
                assert!(io.contains("@atexit(ptr @carrot_rt_flush_locked)"), "{io}");
                assert!(io.contains("call void @carrot_plat_init_stdio()"), "{io}");
                let init_stdio = module.get_function("carrot_plat_init_stdio").unwrap().print_to_string().to_string();
                assert_eq!(init_stdio.matches("@_setmode(").count(), if windows { 3 } else { 0 }, "{init_stdio}");
                assert!(!io.contains("prof_") && !io.contains("stack_guard"), "{io}");

                let app = module.add_function("test_app", void, None);
                let statics = module.add_function("test_statics", void, None);
                define_main(&cx, &module, app, Some(statics), sanitized).unwrap();
                module.verify().unwrap();
                let entry = module.get_function("main").unwrap().print_to_string().to_string();
                let mut expected = vec![
                    "@carrot_rt_prepare_process_io(",
                    "@carrot_rt_prof_flush)",
                    "@carrot_rt_cpu_prof_stop)",
                    "@carrot_rt_cpu_prof_start(",
                ];
                if !sanitized {
                    expected.push("@carrot_rt_install_stack_guard(");
                } else {
                    assert!(!entry.contains("@carrot_rt_install_stack_guard("), "{entry}");
                }
                expected.extend(["@test_statics(", "@test_app("]);
                let mut remainder = entry.as_str();
                for call in expected {
                    let (_, right) = remainder.split_once(call).unwrap_or_else(|| panic!("missing {call}: {entry}"));
                    remainder = right;
                }
            }
        }
    }

    #[test]
    fn wasi_runtime_has_no_native_host_dependencies_and_uses_wasm32_sizes() {
        use inkwell::OptimizationLevel;
        use inkwell::targets::{CodeModel, InitializationConfig, RelocMode, Target, TargetTriple};

        Target::initialize_webassembly(&InitializationConfig::default());
        let triple = TargetTriple::create("wasm32-wasip1");
        let target = Target::from_triple(&triple).unwrap();
        let machine = target
            .create_target_machine(
                &triple,
                "generic",
                "",
                OptimizationLevel::None,
                RelocMode::Static,
                CodeModel::Default,
            )
            .unwrap();
        let data = machine.get_target_data();
        for checking in [false, true] {
            let cx = Context::create();
            let module = cx.create_module("wasi-runtime");
            module.set_triple(&triple);
            module.set_data_layout(&data.get_data_layout());
            let ptr = cx.ptr_type(AddressSpace::default());
            let usize_ty = cx.ptr_sized_int_type(&data, None);
            assert_eq!(usize_ty.get_bit_width(), 32);
            let string_ty = cx.struct_type(&[ptr.into(), usize_ty.into(), usize_ty.into()], false);
            let rt = generate(&cx, &module, usize_ty, string_ty, false, false, false, checking, false).unwrap();
            assert!(rt.subprocess.is_none());
            assert_eq!(process_entry_name(&module), "__main_argc_argv");
            assert_eq!(rt.leak_check.is_some(), checking);
            for symbol in ["fork", "pipe", "socket", "pthread_create", "sigaction", "sched_yield", "backtrace"] {
                assert!(module.get_function(symbol).is_none(), "{symbol}");
            }
            for symbol in ["malloc", "realloc", "write", "read"] {
                let function = module.get_function(symbol).unwrap();
                assert_eq!(function.get_type().get_param_types().last().unwrap().into_int_type().get_bit_width(), 32);
            }
            module.verify().unwrap();
        }
    }

    /// Darwin's arm64 ABI passes unnamed arguments on the stack, so `open`'s mode argument only reaches the C
    /// library when the declaration is variadic. The Windows CRT's `_wopen` is variadic too.
    #[test]
    fn file_open_is_declared_variadic() {
        for windows in [false, true] {
            let cx = Context::create();
            let module = cx.create_module("runtime");
            let ptr = cx.ptr_type(AddressSpace::default());
            let usize_ty = cx.i64_type();
            let string_ty = cx.struct_type(&[ptr.into(), usize_ty.into(), usize_ty.into()], false);
            generate(&cx, &module, usize_ty, string_ty, windows, false, false, false, false)
                .expect("the runtime is generated");
            let symbol = if windows { "_wopen" } else { "open" };
            let open = module.get_function(symbol).unwrap_or_else(|| panic!("{symbol} is declared"));
            assert!(open.get_type().is_var_arg(), "{symbol} must be variadic to pass the create mode");
        }
    }

    /// The open flags differ on every platform, and only the host's can be exercised. The values come from the
    /// systems' C headers: Linux's `O_*`, the different macOS `O_*`, and the Windows CRT's `_O_*`.
    #[test]
    fn open_flags_match_each_platform() {
        assert_eq!(
            open_flag_constants(false, false),
            OpenFlagConstants {
                read_only: 0,
                write_only: 1,
                read_write: 2,
                append: 0o2000,
                truncate: 0o1000,
                create: 0o100,
                exclusive: 0o200,
                binary: 0,
            },
            "Linux"
        );
        assert_eq!(
            open_flag_constants(false, true),
            OpenFlagConstants {
                read_only: 0,
                write_only: 1,
                read_write: 2,
                append: 0x0008,
                truncate: 0x0400,
                create: 0x0200,
                exclusive: 0x0800,
                binary: 0,
            },
            "macOS"
        );
        assert_eq!(
            open_flag_constants(true, false),
            OpenFlagConstants {
                read_only: 0x0000,
                write_only: 0x0001,
                read_write: 0x0002,
                append: 0x0008,
                truncate: 0x0200,
                create: 0x0100,
                exclusive: 0x0400,
                binary: 0x8000,
            },
            "the Windows CRT"
        );
        assert_eq!(open_create_mode(false), 0o666, "Unix honors the umask over these bits");
        assert_eq!(open_create_mode(true), 0o600, "the CRT takes only _S_IREAD and _S_IWRITE");
    }

    /// The Windows structures the runtime fills by byte offset, mirrored so a wrong offset fails on any host.
    #[repr(C)]
    struct WindowsSecurityAttributes {
        length: u32,
        descriptor: *mut std::ffi::c_void,
        inherit: i32,
    }

    #[repr(C)]
    struct WindowsStartupInfoW {
        cb: u32,
        reserved: *mut std::ffi::c_void,
        desktop: *mut std::ffi::c_void,
        title: *mut std::ffi::c_void,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_chars: u32,
        y_chars: u32,
        fill: u32,
        flags: u32,
        show: u16,
        reserved2: u16,
        reserved2_ptr: *mut u8,
        std_input: *mut std::ffi::c_void,
        std_output: *mut std::ffi::c_void,
        std_error: *mut std::ffi::c_void,
    }

    #[repr(C)]
    struct WindowsProcessInformation {
        process: *mut std::ffi::c_void,
        thread: *mut std::ffi::c_void,
        pid: u32,
        thread_id: u32,
    }

    /// `CreateProcessW` receives `SECURITY_ATTRIBUTES`, `STARTUPINFOW`, and `PROCESS_INFORMATION` through
    /// raw buffers whose fields the runtime writes at fixed offsets, so the sizes and offsets are checked on the
    /// host even though only Windows executes the spawn path.
    #[test]
    fn windows_spawn_structures_match_the_runtime_offsets() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<WindowsSecurityAttributes>(), 24);
        assert_eq!(offset_of!(WindowsSecurityAttributes, descriptor), 8);
        assert_eq!(offset_of!(WindowsSecurityAttributes, inherit), 16);
        assert_eq!(size_of::<WindowsStartupInfoW>(), 104);
        assert_eq!(offset_of!(WindowsStartupInfoW, flags), 60);
        assert_eq!(offset_of!(WindowsStartupInfoW, std_input), 80);
        assert_eq!(offset_of!(WindowsStartupInfoW, std_output), 88);
        assert_eq!(offset_of!(WindowsStartupInfoW, std_error), 96);
        assert_eq!(size_of::<WindowsProcessInformation>(), 24);
        assert_eq!(offset_of!(WindowsProcessInformation, process), 0);
        assert_eq!(offset_of!(WindowsProcessInformation, thread), 8);
        assert_eq!(offset_of!(WindowsProcessInformation, pid), 16);
    }

    /// The runtime must verify on both platform paths. The suite can execute only the host's implementation,
    /// so verify the generated IR of the other one too.
    #[test]
    fn the_runtime_verifies_on_every_platform_path() {
        for windows in [false, true] {
            for checking in [false, true] {
                let cx = Context::create();
                let module = cx.create_module("runtime");
                let ptr = cx.ptr_type(AddressSpace::default());
                let usize_ty = cx.i64_type();
                let string_ty = cx.struct_type(&[ptr.into(), usize_ty.into(), usize_ty.into()], false);
                generate(&cx, &module, usize_ty, string_ty, windows, false, false, checking, false)
                    .unwrap_or_else(|e| panic!("generating the runtime (windows={windows}) failed: {e}"));
                module.verify().unwrap_or_else(|e| {
                    panic!("the runtime (windows={windows}, checking={checking}) does not verify: {e}")
                });
            }
        }
    }

    /// Interrupted pipe waits and reads are retried, pipe failures keep the system code, and a launch flushes
    /// standard output under its lock (issues #2257, #2259).
    #[test]
    fn pipe_reads_retry_interrupts_and_process_launches_use_the_locked_flush() {
        use inkwell::values::AnyValue;

        for windows in [false, true] {
            let cx = Context::create();
            let module = cx.create_module("runtime");
            let ptr = cx.ptr_type(AddressSpace::default());
            let usize_ty = cx.i64_type();
            let string_ty = cx.struct_type(&[ptr.into(), usize_ty.into(), usize_ty.into()], false);
            generate(&cx, &module, usize_ty, string_ty, windows, false, false, false, false).unwrap();
            module.verify().unwrap();
            let spawn = module.get_function("carrot_rt_process_spawn").unwrap().print_to_string().to_string();
            assert!(spawn.contains("@carrot_rt_flush_checked("), "{spawn}");
            assert!(!spawn.contains("call i32 @carrot_rt_flush("), "{spawn}");
            let read = module.get_function("carrot_rt_pipe_read").unwrap().print_to_string().to_string();
            assert_eq!(read.contains("read.check"), !windows, "{read}");
            let both = module.get_function("carrot_rt_pipe_read_both").unwrap().print_to_string().to_string();
            assert!(!both.contains("ret i32 -1"), "{both}");
            assert_eq!(both.contains("both.poll.check"), !windows, "{both}");
            if !windows {
                let wait = module.get_function("carrot_rt_process_wait").unwrap().print_to_string().to_string();
                assert!(wait.contains("wait.loop") && wait.contains("wait.check"), "{wait}");
            }
        }
    }

    #[cfg(unix)]
    use std::ffi::{CStr, CString, c_char};
    use std::ffi::{c_int, c_void};

    /// The host's own `stat`/`lstat`, with the same symbol the runtime calls. The test reads the fields the
    /// runtime reads through `STAT_*_OFFSET`, so a wrong layout fails on the host that has it.
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    unsafe extern "C" {
        #[link_name = "lstat$INODE64"]
        fn host_lstat(path: *const c_char, buf: *mut c_void) -> c_int;
    }
    #[cfg(all(unix, not(all(target_os = "macos", target_arch = "x86_64"))))]
    unsafe extern "C" {
        #[link_name = "lstat"]
        fn host_lstat(path: *const c_char, buf: *mut c_void) -> c_int;
    }
    #[cfg(windows)]
    unsafe extern "C" {
        #[link_name = "_wstat64"]
        fn host_lstat(path: *const u16, buf: *mut c_void) -> c_int;
    }

    fn stat_probe(path: &std::path::Path) -> Vec<i64> {
        #[cfg(unix)]
        let cpath = CString::new(path.to_str().expect("a UTF-8 temporary path")).expect("no NUL in the path");
        #[cfg(windows)]
        let cpath: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
        };
        let mut buf = vec![0i64; SysLayout::host().stat_words as usize];
        // SAFETY: `buf` contains at least the bytes the C function writes, aligned to 8 bytes.
        // The UTF-8 path on Unix and wide path on Windows are both NUL-terminated.
        let status = unsafe { host_lstat(cpath.as_ptr(), buf.as_mut_ptr().cast()) };
        assert_eq!(status, 0, "stat of {}", path.display());
        buf
    }

    fn field(buf: &[i64], offset: u64, bytes: u32) -> i64 {
        // SAFETY: every offset this module reads is inside the buffer (checked by `stat_layout_fits_the_buffer`),
        // and a `stat` result is a plain sequence of integers.
        unsafe {
            let at = (buf.as_ptr() as *const u8).add(offset as usize);
            match bytes {
                2 => i64::from(*(at as *const i16)),
                4 => i64::from(*(at as *const i32)),
                _ => *(at as *const i64),
            }
        }
    }

    #[test]
    fn stat_layout_fits_the_buffer() {
        let bytes = u64::from(SysLayout::host().stat_words) * 8;
        assert!(SysLayout::host().stat_size_offset + 8 <= bytes, "st_size is inside the buffer");
        assert!(
            SysLayout::host().stat_mode_offset + u64::from(SysLayout::host().stat_mode_bytes) <= bytes,
            "st_mode is inside the buffer"
        );
        assert!(SysLayout::host().stat_atime_offset + 8 <= bytes, "st_atime is inside the buffer");
        assert!(SysLayout::host().stat_mtime_offset + 8 <= bytes, "st_mtime is inside the buffer");
        assert!(u64::from(SysLayout::host().stat_words) * 8 >= std::mem::size_of::<libc::stat>() as u64);
    }

    #[test]
    fn stat_layout_matches_the_host() {
        let dir = std::env::temp_dir().join(format!("carrot-stat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let path = dir.join("probe-設定🌱.txt");
        std::fs::write(&path, b"12345").expect("a probe file");
        let buf = stat_probe(&path);
        assert_eq!(field(&buf, SysLayout::host().stat_size_offset, 8), 5, "st_size is the file's length");
        let meta = std::fs::metadata(&path).expect("the probe file's metadata");
        assert_eq!(field(&buf, SysLayout::host().stat_size_offset, 8) as u64, meta.len());
        let modified = meta.modified().expect("a modification time");
        let seconds = modified.duration_since(std::time::UNIX_EPOCH).expect("after the epoch").as_secs() as i64;
        assert_eq!(
            field(&buf, SysLayout::host().stat_mtime_offset, 8),
            seconds,
            "st_mtime is in seconds since the epoch"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = field(&buf, SysLayout::host().stat_mode_offset, SysLayout::host().stat_mode_bytes) as u32;
            assert_eq!(mode & 0o7777, meta.permissions().mode() & 0o7777, "st_mode is the file's mode");
            let kind = mode & 0o170000;
            assert_eq!(kind, 0o100000, "a regular file");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reading a directory through `readdir` at `DIRENT_NAME_OFFSET` yields the entry names. The listing order is
    /// the system's, so the test creates a known entry and checks the names it reads include `.`, `..`, and that
    /// entry; a wrong offset reads garbage instead.
    #[cfg(unix)]
    #[test]
    fn dirent_name_offset_matches_the_host() {
        unsafe extern "C" {
            fn opendir(path: *const c_char) -> *mut c_void;
            fn readdir(dir: *mut c_void) -> *mut c_void;
            fn closedir(dir: *mut c_void) -> c_int;
        }
        let dir = std::env::temp_dir().join(format!("carrot-dirent-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        std::fs::write(dir.join("probe-name.txt"), b"x").expect("a probe file");
        let cpath = CString::new(dir.to_str().expect("a UTF-8 temporary path")).expect("no NUL in the path");
        let mut names = Vec::new();
        // SAFETY: `opendir` gets a NUL-terminated path, `readdir` returns a `struct dirent` whose `d_name` this
        // module reads at the host's offset, and the stream is closed once.
        unsafe {
            let stream = opendir(cpath.as_ptr());
            assert!(!stream.is_null(), "opendir({})", dir.display());
            loop {
                let entry = readdir(stream);
                if entry.is_null() {
                    break;
                }
                let name = CStr::from_ptr(
                    (entry as *const u8).add(SysLayout::host().dirent_name_offset as usize) as *const c_char
                );
                names.push(name.to_string_lossy().into_owned());
            }
            closedir(stream);
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert!(names.iter().any(|name| name == "."), "the listing has `.`: {names:?}");
        assert!(names.iter().any(|name| name == ".."), "the listing has `..`: {names:?}");
        assert!(names.iter().any(|name| name == "probe-name.txt"), "the entry name is read: {names:?}");
    }

    /// The Windows filter runs on what is left of the main stack, after the exception dispatcher has used part of
    /// it. The system's default guarantee leaves too little for the flush and the write, so the guard reserves a
    /// large one before it registers the filter; without it the process can die without its message (which made
    /// `m02_basics/stack_overflow_aborts` flaky on Windows).
    #[test]
    fn the_windows_stack_guard_reserves_room_for_its_handler() {
        let cx = Context::create();
        let module = cx.create_module("runtime");
        let ptr_ty = cx.ptr_type(AddressSpace::default());
        let usize_ty = cx.i64_type();
        let string_ty = cx.struct_type(&[ptr_ty.into(), usize_ty.into(), usize_ty.into()], false);
        generate(&cx, &module, usize_ty, string_ty, true, false, false, false, false).expect("the runtime generates");
        let ir = module.print_to_string().to_string();
        let guarantee =
            ir.find("call i32 @SetThreadStackGuarantee").expect("the Windows guard reserves a stack guarantee");
        let filter = ir.find("call ptr @AddVectoredExceptionHandler").expect("the Windows guard installs its filter");
        assert!(guarantee < filter, "the guarantee is reserved before the filter is installed:\n{ir}");
        assert!(
            ir.contains(&format!("store i32 {STACK_GUARANTEE}, ptr")),
            "the guarantee is {STACK_GUARANTEE} bytes:\n{ir}"
        );
    }
}
