//! The thin platform layer for the generated runtime (issue #336).
//!
//! This module owns two things that belong to the target platform rather than the host:
//!
//! 1. **System structure layouts and constants** ([`SysLayout`]): the offsets of `struct stat`, `struct dirent`, and
//!    `struct addrinfo`, socket option numbers, and `errno` / Winsock retry codes (`spec/cross-compilation.md`, XC5).
//! 2. **Generated platform wrappers and contracted C-library declarations** (`carrot_plat_*`): every system call whose
//!    symbol name, parameter width, or behavior differs across targets (`write`/`_write`, `read`/`_read`,
//!    `isatty`/`_isatty`, `_setmode`, `close`/`_close`, `lseek`/`_lseeki64`, `fsync`/`_commit`,
//!    `ftruncate`/`_chsize_s`, `sched_yield`/`SwitchToThread`, `fopen`/`_wfopen`, `system` wait-status decoding, and
//!    `abort`/`_set_abort_behavior`/browser `exit`) is isolated here. `runtime.rs` calls these uniform internal helpers
//!    instead of branching on target libc names inline.
//!
//! ## Contract for `atoi`, `strlen`, `fopen`, `system`, and `abort`
//!
//! See `spec/cross-compilation.md` (XC5a) for the full target matrix:
//!
//! - `atoi(ptr) -> i32`: parses an ASCII decimal integer into a 32-bit C `int` on every native and WASI target,
//!   independent of C's `long` width (32-bit on Windows LLP64, 64-bit on Unix LP64). Used only by the test/bench
//!   harnesses for small non-negative harness indices; not emitted on browser Wasm.
//! - `strlen(ptr) -> usize`: returns the byte length before the first NUL byte as `size_t` (`i64` on 64-bit native
//!   targets, `i32` on 32-bit Wasm). Safe only on NUL-terminated byte buffers; Windows wide strings use `wcslen`.
//! - `fopen(ptr, ptr) -> ptr` (and `_wfopen` on Windows): returns an opaque `FILE*` or `NULL` on failure. Byte-path
//!   callers (fuzz/profile inputs) pass `"rb"`/`"wb"` to `fopen`; runtime filesystem helpers call
//!   [`fopen_stream`] (`carrot_plat_fopen_stream`), which dispatches to `_wfopen` with UTF-16 path and mode on Windows
//!   and `fopen` with UTF-8 path and mode elsewhere, always in binary mode so no `\r\n` translation occurs.
//! - `system(ptr) -> i32`: invokes the host shell (`/bin/sh -c` on POSIX, `cmd.exe /c` on Windows) and returns `-1`
//!   if the shell cannot be started (setting `errno`). On Windows the non-`-1` value is the command's exit code
//!   directly; on POSIX it is a `wait(2)` status whose exit code is `(status >> 8) & 0xff`. [`system_decode_status`]
//!   normalizes both targets to the same exit-code contract.
//! - `abort() -> !`: terminates the process abnormally without running `atexit` handlers (`noreturn`). [`abort`]
//!   (`carrot_plat_abort`) suppresses the MSVC CRT crash dialog and Windows Error Reporting via
//!   `_set_abort_behavior(0, _WRITE_ABORT_MSG | _CALL_REPORTFAULT)` before calling `abort()` on Windows, calls
//!   `abort()` directly on Unix/WASI, and calls the host `exit(1)` import on browser Wasm.

use crate::emit::{GenResult, llvm_err};
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::types::{FunctionType, IntType};
use inkwell::values::FunctionValue;
use inkwell::{AddressSpace, IntPredicate};

/// Whether `module` targets browser WebAssembly (`wasm32-unknown-unknown`, `spec/wasm.md`).
pub(crate) fn is_browser(module: &Module<'_>) -> bool {
    let triple = module.get_triple();
    triple.as_str().to_bytes() == b"wasm32-unknown-unknown"
}

/// Declares (or reuses) an external C-library or CRT function in `module`.
fn declare_c<'ctx>(module: &Module<'ctx>, name: &str, ty: FunctionType<'ctx>) -> FunctionValue<'ctx> {
    module.get_function(name).unwrap_or_else(|| module.add_function(name, ty, None))
}

fn mark_noreturn<'ctx>(cx: &'ctx Context, f: FunctionValue<'ctx>) {
    let attr = cx.create_enum_attribute(Attribute::get_named_enum_kind_id("noreturn"), 0);
    f.add_attribute(AttributeLoc::Function, attr);
}

/// `atoi(ptr) -> i32`: C `int` decimal parser (same ABI on every native and WASI target).
pub(crate) fn atoi<'ctx>(cx: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    declare_c(module, "atoi", i32_ty.fn_type(&[ptr_ty.into()], false))
}

/// `strlen(ptr) -> usize`: NUL-terminated byte length (`size_t` matches `usize_ty` on every target).
pub(crate) fn strlen<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, usize_ty: IntType<'ctx>) -> FunctionValue<'ctx> {
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    declare_c(module, "strlen", usize_ty.fn_type(&[ptr_ty.into()], false))
}

/// `fopen(path: ptr, mode: ptr) -> ptr`: C `FILE*` opener for NUL-terminated byte paths (always binary mode `"rb"`/`"wb"`).
pub(crate) fn fopen<'ctx>(cx: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    declare_c(module, "fopen", ptr_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false))
}

/// `system(cmd: ptr) -> i32`: invokes the platform shell; decode the status with [`system_decode_status`].
pub(crate) fn system<'ctx>(cx: &'ctx Context, module: &Module<'ctx>) -> FunctionValue<'ctx> {
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    declare_c(module, "system", i32_ty.fn_type(&[ptr_ty.into()], false))
}

/// `carrot_plat_init_stdio() -> void`: switches standard descriptors 0, 1, 2 to binary mode (`_setmode(..., O_BINARY)`)
/// on Windows so output is binary-safe with no `\r\n` translation; no-op on Unix, WASI, and browser Wasm.
pub(crate) fn init_stdio<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_init_stdio";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let f = module.add_function(NAME, cx.void_type().fn_type(&[], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    if windows {
        let i32_ty = cx.i32_type();
        let setmode = declare_c(module, "_setmode", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], false));
        const O_BINARY: u64 = 0x8000;
        for fd in 0..3 {
            let args = [i32_ty.const_int(fd, false).into(), i32_ty.const_int(O_BINARY, false).into()];
            b.build_call(setmode, &args, "").map_err(llvm_err)?;
        }
    }
    b.build_return(None).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_isatty(fd: i32) -> i32`: `_isatty` on Windows, `isatty` on Unix and WASI.
pub(crate) fn isatty<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, windows: bool) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_isatty";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let f = module.add_function(NAME, i32_ty.fn_type(&[i32_ty.into()], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let fd = f.get_nth_param(0).expect("fd").into_int_value();
    let sym = if windows { "_isatty" } else { "isatty" };
    let target = declare_c(module, sym, i32_ty.fn_type(&[i32_ty.into()], false));
    let res = b
        .build_call(target, &[fd.into()], "isatty")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("isatty returns i32")
        .into_int_value();
    b.build_return(Some(&res)).map_err(llvm_err)?;
    Ok(f)
}

/// Physical writes to the native standard handles. Keep these out of the Wasm
/// runtime: a browser has no libc signals and WASI has no Windows console.
pub(crate) fn native_stream_writer<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
    darwin: bool,
    android: bool,
) -> GenResult<FunctionValue<'ctx>> {
    let source = if windows {
        include_str!("stdio/windows.ll").to_owned()
    } else {
        include_str!("stdio/unix.ll")
            .replace(
                "@ERRNO@",
                if darwin {
                    "@__error"
                } else if android {
                    "@__errno"
                } else {
                    "@__errno_location"
                },
            )
            .replace("@BLOCK@", if darwin { "1" } else { "0" })
            .replace("@SETMASK@", if darwin { "3" } else { "2" })
    };
    let buffer = inkwell::memory_buffer::MemoryBuffer::create_from_memory_range_copy(source.as_bytes(), "stdio");
    let part = cx.create_module_from_ir(buffer).map_err(|e| format!("invalid native stdio IR: {e}"))?;
    part.set_triple(&module.get_triple());
    part.set_data_layout(&module.get_data_layout());
    module.link_in_module(part).map_err(|e| format!("linking native stdio: {e}"))?;
    if let Some(prefix) = module.get_function("carrot_rt_utf8_prefix") {
        prefix.set_linkage(Linkage::Internal);
    }
    let writer = module.get_function("carrot_rt_write_progress").ok_or("missing native stdio writer")?;
    writer.set_linkage(Linkage::Internal);
    Ok(writer)
}

/// `carrot_plat_write(fd: i32, buf: ptr, len: usize) -> isize`: writes up to `len` bytes to `fd`.
/// On Windows truncates `len` to 32-bit `unsigned int` for `_write` and sign-extends the `int` result to `usize_ty`;
/// on browser Wasm imports the host `write` function; on Unix/WASI calls POSIX `write`.
pub(crate) fn write<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    usize_ty: IntType<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_write";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let ty = usize_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), usize_ty.into()], false);
    let f = module.add_function(NAME, ty, Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let fd = f.get_nth_param(0).expect("fd").into_int_value();
    let buf = f.get_nth_param(1).expect("buf").into_pointer_value();
    let len = f.get_nth_param(2).expect("len").into_int_value();
    let written = if is_browser(module) {
        let host = crate::browserrt::import(cx, module, "write", ty);
        b.build_call(host, &[fd.into(), buf.into(), len.into()], "written")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("write returns a count")
            .into_int_value()
    } else if windows {
        let raw = declare_c(module, "_write", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), i32_ty.into()], false));
        let count = b.build_int_truncate(len, i32_ty, "count").map_err(llvm_err)?;
        let n = b
            .build_call(raw, &[fd.into(), buf.into(), count.into()], "n")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("_write returns i32")
            .into_int_value();
        b.build_int_s_extend(n, usize_ty, "written").map_err(llvm_err)?
    } else {
        let raw = declare_c(module, "write", ty);
        b.build_call(raw, &[fd.into(), buf.into(), len.into()], "written")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("write returns ssize_t")
            .into_int_value()
    };
    b.build_return(Some(&written)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_read(fd: i32, buf: ptr, len: usize) -> isize`: reads up to `len` bytes from `fd`.
/// On Windows truncates `len` to 32-bit `unsigned int` for `_read` and sign-extends the `int` result to `usize_ty`;
/// on Unix/WASI calls POSIX `read`.
pub(crate) fn read<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    usize_ty: IntType<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_read";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let ty = usize_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), usize_ty.into()], false);
    let f = module.add_function(NAME, ty, Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let fd = f.get_nth_param(0).expect("fd").into_int_value();
    let buf = f.get_nth_param(1).expect("buf").into_pointer_value();
    let len = f.get_nth_param(2).expect("len").into_int_value();
    let n = if windows {
        let raw = declare_c(module, "_read", i32_ty.fn_type(&[i32_ty.into(), ptr_ty.into(), i32_ty.into()], false));
        let count = b.build_int_truncate(len, i32_ty, "count").map_err(llvm_err)?;
        let r = b
            .build_call(raw, &[fd.into(), buf.into(), count.into()], "n")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("_read returns i32")
            .into_int_value();
        b.build_int_s_extend(r, usize_ty, "read").map_err(llvm_err)?
    } else {
        let raw = declare_c(module, "read", ty);
        b.build_call(raw, &[fd.into(), buf.into(), len.into()], "read")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("read returns ssize_t")
            .into_int_value()
    };
    b.build_return(Some(&n)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_close(fd: i32) -> i32`: `_close` on Windows, `close` elsewhere.
pub(crate) fn close<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, windows: bool) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_close";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let f = module.add_function(NAME, i32_ty.fn_type(&[i32_ty.into()], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let fd = f.get_nth_param(0).expect("fd").into_int_value();
    let sym = if windows { "_close" } else { "close" };
    let target = declare_c(module, sym, i32_ty.fn_type(&[i32_ty.into()], false));
    let res = b
        .build_call(target, &[fd.into()], "close")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("close returns i32")
        .into_int_value();
    b.build_return(Some(&res)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_lseek(fd: i32, offset: i64, whence: i32) -> i64`: `_lseeki64` on Windows, `lseek` elsewhere.
pub(crate) fn lseek<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, windows: bool) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_lseek";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let (i32_ty, i64_ty) = (cx.i32_type(), cx.i64_type());
    let ty = i64_ty.fn_type(&[i32_ty.into(), i64_ty.into(), i32_ty.into()], false);
    let f = module.add_function(NAME, ty, Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let (fd, offset, whence) = (
        f.get_nth_param(0).expect("fd").into_int_value(),
        f.get_nth_param(1).expect("offset").into_int_value(),
        f.get_nth_param(2).expect("whence").into_int_value(),
    );
    let sym = if windows { "_lseeki64" } else { "lseek" };
    let target = declare_c(module, sym, ty);
    let pos = b
        .build_call(target, &[fd.into(), offset.into(), whence.into()], "pos")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("lseek returns i64")
        .into_int_value();
    b.build_return(Some(&pos)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_fsync(fd: i32) -> i32`: `_commit` on Windows, `fsync` elsewhere.
pub(crate) fn fsync<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, windows: bool) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_fsync";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let f = module.add_function(NAME, i32_ty.fn_type(&[i32_ty.into()], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let fd = f.get_nth_param(0).expect("fd").into_int_value();
    let sym = if windows { "_commit" } else { "fsync" };
    let target = declare_c(module, sym, i32_ty.fn_type(&[i32_ty.into()], false));
    let res = b
        .build_call(target, &[fd.into()], "sync")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("fsync returns i32")
        .into_int_value();
    b.build_return(Some(&res)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_ftruncate(fd: i32, size: i64) -> i32`: `_chsize_s` on Windows, `ftruncate` elsewhere.
pub(crate) fn ftruncate<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_ftruncate";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let (i32_ty, i64_ty) = (cx.i32_type(), cx.i64_type());
    let ty = i32_ty.fn_type(&[i32_ty.into(), i64_ty.into()], false);
    let f = module.add_function(NAME, ty, Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let (fd, size) =
        (f.get_nth_param(0).expect("fd").into_int_value(), f.get_nth_param(1).expect("size").into_int_value());
    let sym = if windows { "_chsize_s" } else { "ftruncate" };
    let target = declare_c(module, sym, ty);
    let res = b
        .build_call(target, &[fd.into(), size.into()], "trunc")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("ftruncate returns i32")
        .into_int_value();
    b.build_return(Some(&res)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_yield() -> void`: `SwitchToThread` on Windows, `sched_yield` elsewhere.
pub(crate) fn yield_thread<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_yield";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let f = module.add_function(NAME, cx.void_type().fn_type(&[], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let sym = if windows { "SwitchToThread" } else { "sched_yield" };
    let target = declare_c(module, sym, i32_ty.fn_type(&[], false));
    b.build_call(target, &[], "").map_err(llvm_err)?;
    b.build_return(None).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_fopen_stream(path: ptr, mode: ptr) -> ptr`: `_wfopen` (UTF-16) on Windows, `fopen` (UTF-8) elsewhere.
pub(crate) fn fopen_stream<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_fopen_stream";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let ptr_ty = cx.ptr_type(AddressSpace::default());
    let ty = ptr_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false);
    let f = module.add_function(NAME, ty, Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let (path, mode) = (
        f.get_nth_param(0).expect("path").into_pointer_value(),
        f.get_nth_param(1).expect("mode").into_pointer_value(),
    );
    let sym = if windows { "_wfopen" } else { "fopen" };
    let target = declare_c(module, sym, ty);
    let fp = b
        .build_call(target, &[path.into(), mode.into()], "fp")
        .map_err(llvm_err)?
        .try_as_basic_value()
        .basic()
        .expect("fopen returns ptr")
        .into_pointer_value();
    b.build_return(Some(&fp)).map_err(llvm_err)?;
    Ok(f)
}

/// `carrot_plat_system_decode_status(status: i32) -> i32`: normalizes the return value of `system(3)`.
/// On Windows `system` already returns the command exit code (`-1` on failure); on POSIX it returns a `wait(2)`
/// status whose exit code is `(status >> 8) & 0xff`, with `-1` preserved.
pub(crate) fn system_decode_status<'ctx>(
    cx: &'ctx Context,
    module: &Module<'ctx>,
    windows: bool,
) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_system_decode_status";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let i32_ty = cx.i32_type();
    let f = module.add_function(NAME, i32_ty.fn_type(&[i32_ty.into()], false), Some(Linkage::Internal));
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    let status = f.get_nth_param(0).expect("status").into_int_value();
    if windows {
        b.build_return(Some(&status)).map_err(llvm_err)?;
    } else {
        let minus_one = i32_ty.const_all_ones();
        let failed = b.build_int_compare(IntPredicate::EQ, status, minus_one, "failed").map_err(llvm_err)?;
        let shift = b.build_right_shift(status, i32_ty.const_int(8, false), false, "shift").map_err(llvm_err)?;
        let code = b.build_and(shift, i32_ty.const_int(0xff, false), "code").map_err(llvm_err)?;
        let result = b.build_select(failed, minus_one, code, "result").map_err(llvm_err)?;
        b.build_return(Some(&result)).map_err(llvm_err)?;
    }
    Ok(f)
}

/// `carrot_plat_abort() -> !`: aborts the process without running `atexit` handlers.
/// On browser Wasm calls the host `exit(1)` import; on Windows suppresses the CRT abort dialog and WER via
/// `_set_abort_behavior` before calling `abort()`; on Unix/WASI calls `abort()` directly.
pub(crate) fn abort<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, windows: bool) -> GenResult<FunctionValue<'ctx>> {
    const NAME: &str = "carrot_plat_abort";
    if let Some(f) = module.get_function(NAME) {
        return Ok(f);
    }
    let void = cx.void_type();
    let f = module.add_function(NAME, void.fn_type(&[], false), Some(Linkage::Internal));
    mark_noreturn(cx, f);
    let b = cx.create_builder();
    b.position_at_end(cx.append_basic_block(f, "entry"));
    if is_browser(module) {
        let i32_ty = cx.i32_type();
        let host_exit = crate::browserrt::import(cx, module, "exit", void.fn_type(&[i32_ty.into()], false));
        b.build_call(host_exit, &[i32_ty.const_int(1, false).into()], "").map_err(llvm_err)?;
        b.build_unreachable().map_err(llvm_err)?;
        return Ok(f);
    }
    let raw_abort = declare_c(module, "abort", void.fn_type(&[], false));
    mark_noreturn(cx, raw_abort);
    if windows {
        let i32_ty = cx.i32_type();
        let set = declare_c(module, "_set_abort_behavior", i32_ty.fn_type(&[i32_ty.into(), i32_ty.into()], false));
        const WRITE_ABORT_MSG_AND_CALL_REPORTFAULT: u64 = 0x1 | 0x2;
        let args = [i32_ty.const_zero().into(), i32_ty.const_int(WRITE_ABORT_MSG_AND_CALL_REPORTFAULT, false).into()];
        b.build_call(set, &args, "").map_err(llvm_err)?;
    }
    b.build_call(raw_abort, &[], "").map_err(llvm_err)?;
    b.build_unreachable().map_err(llvm_err)?;
    Ok(f)
}

/// The system constants of one platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SysLayout {
    /// The offset of `d_name` in a `struct dirent`. Windows has no `dirent`; its listing reads `WIN32_FIND_DATAW`.
    pub dirent_name_offset: u64,
    /// The offset of `d_type` in a `struct dirent`, the entry's kind as the listing reports it (issue #1127).
    pub dirent_type_offset: u64,
    /// The size of a `struct stat`, in whole 8-byte words, so the buffer is 8-byte aligned.
    pub stat_words: u32,
    /// The fields the runtime reads from `struct stat`.
    pub stat_size_offset: u64,
    pub stat_mode_offset: u64,
    pub stat_atime_offset: u64,
    pub stat_mtime_offset: u64,
    /// `st_mode` is 16 bits on macOS and Windows, and 32 on Linux.
    pub stat_mode_bytes: u32,
    /// The fields of `struct addrinfo` the resolver reads, and its size.
    pub addrinfo_family_offset: u64,
    pub addrinfo_addr_offset: u64,
    pub addrinfo_next_offset: u64,
    pub addrinfo_size: u64,
    pub sol_socket: i32,
    pub so_error: i32,
    pub so_reuseaddr: i32,
    pub tcp_nodelay: i32,
    /// `send`'s flag that turns a write to a peer that has gone away into `EPIPE` instead of a `SIGPIPE`. Only Linux
    /// has it; macOS takes `SO_NOSIGPIPE` on the socket instead, and Windows raises no signal.
    pub msg_nosignal: i32,
    /// `fcntl`'s "get the file status flags", "set them", and the non-blocking bit among them (Unix only; the
    /// Windows values are placeholders for a branch it never runs).
    pub f_getfl: i32,
    pub f_setfl: i32,
    pub o_nonblock: i32,
    /// The error numbers that mean "try again": a non-blocking call would block, a connect is still in progress, or a
    /// signal interrupted the call. On Windows these are the Winsock codes `WSAGetLastError` reports.
    pub retry_codes: &'static [i32],
}

impl SysLayout {
    /// The layout of the platform named by the triple's parts.
    pub(crate) fn new(windows: bool, darwin: bool, aarch64: bool) -> SysLayout {
        if windows {
            // `_stat64` and `WIN32_FIND_DATAW` are the same on x86-64 and arm64.
            SysLayout {
                dirent_name_offset: 0,
                dirent_type_offset: 0,
                stat_words: 7,
                stat_size_offset: 24,
                stat_mode_offset: 6,
                stat_atime_offset: 32,
                stat_mtime_offset: 40,
                stat_mode_bytes: 2,
                addrinfo_family_offset: 4,
                addrinfo_addr_offset: 32,
                addrinfo_next_offset: 40,
                addrinfo_size: 48,
                sol_socket: 0xffff,
                so_error: 0x1007,
                so_reuseaddr: 0x0004,
                tcp_nodelay: 1,
                msg_nosignal: 0,
                f_getfl: 3,
                f_setfl: 4,
                o_nonblock: 0x800,
                retry_codes: &[10035, 10036, 10004, 10037, 10055],
            }
        } else if darwin {
            // The 64-bit-inode `struct stat` and `struct dirent`, the same on Intel and Apple silicon.
            SysLayout {
                dirent_name_offset: 21,
                dirent_type_offset: 20,
                stat_words: 18,
                stat_size_offset: 96,
                stat_mode_offset: 4,
                stat_atime_offset: 32,
                stat_mtime_offset: 48,
                stat_mode_bytes: 2,
                addrinfo_family_offset: 4,
                addrinfo_addr_offset: 32,
                addrinfo_next_offset: 40,
                addrinfo_size: 48,
                sol_socket: 0xffff,
                so_error: 0x1007,
                so_reuseaddr: 0x0004,
                tcp_nodelay: 1,
                msg_nosignal: 0,
                f_getfl: 3,
                f_setfl: 4,
                o_nonblock: 0x4,
                retry_codes: &[35, 35, 36, 4],
            }
        } else {
            // glibc. `struct stat` differs between x86-64 (144 bytes) and arm64 (128 bytes); the rest is the same.
            let (stat_words, stat_mode_offset) = if aarch64 { (16, 16) } else { (18, 24) };
            SysLayout {
                dirent_name_offset: 19,
                dirent_type_offset: 18,
                stat_words,
                stat_size_offset: 48,
                stat_mode_offset,
                stat_atime_offset: 72,
                stat_mtime_offset: 88,
                stat_mode_bytes: 4,
                addrinfo_family_offset: 4,
                addrinfo_addr_offset: 24,
                addrinfo_next_offset: 40,
                addrinfo_size: 48,
                sol_socket: 1,
                so_error: 4,
                so_reuseaddr: 2,
                tcp_nodelay: 1,
                msg_nosignal: 0x4000,
                f_getfl: 3,
                f_setfl: 4,
                o_nonblock: 0x800,
                retry_codes: &[11, 11, 115, 4],
            }
        }
    }

    /// Android's LP64 bionic keeps the Linux stat/dirent and socket ABI, except addrinfo's pointer order.
    pub(crate) fn android(aarch64: bool) -> SysLayout {
        SysLayout { addrinfo_addr_offset: 32, ..Self::new(false, false, aarch64) }
    }

    /// wasi-libc's wasm32 Preview 1 structures (verified with WASI SDK's C headers).
    pub(crate) fn wasi() -> SysLayout {
        SysLayout {
            dirent_name_offset: 9,
            dirent_type_offset: 8,
            // stat's fields used by the runtime match Linux x86_64 in this ABI. Network
            // constants are never read because the WASI tier does not emit socket functions.
            ..Self::new(false, false, false)
        }
    }

    /// The layout of the machine the compiler runs on.
    #[cfg(test)]
    pub(crate) fn host() -> SysLayout {
        SysLayout::new(cfg!(windows), cfg!(target_os = "macos"), cfg!(target_arch = "aarch64"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every number of the host's table is what the host's C headers say.
    #[cfg(unix)]
    #[test]
    fn the_host_layout_is_the_host_c_layout() {
        let l = SysLayout::host();
        assert_eq!(l.dirent_name_offset, std::mem::offset_of!(libc::dirent, d_name) as u64);
        assert_eq!(l.dirent_type_offset, std::mem::offset_of!(libc::dirent, d_type) as u64);
        assert_eq!(l.stat_words, (std::mem::size_of::<libc::stat>() as u32).div_ceil(8));
        assert_eq!(l.stat_size_offset, std::mem::offset_of!(libc::stat, st_size) as u64);
        assert_eq!(l.stat_mode_offset, std::mem::offset_of!(libc::stat, st_mode) as u64);
        assert_eq!(l.stat_atime_offset, std::mem::offset_of!(libc::stat, st_atime) as u64);
        assert_eq!(l.stat_mtime_offset, std::mem::offset_of!(libc::stat, st_mtime) as u64);
        let mode_bytes = std::mem::size_of::<libc::mode_t>();
        assert_eq!(l.stat_mode_bytes as usize, mode_bytes);
        assert_eq!(l.addrinfo_family_offset, std::mem::offset_of!(libc::addrinfo, ai_family) as u64);
        assert_eq!(l.addrinfo_addr_offset, std::mem::offset_of!(libc::addrinfo, ai_addr) as u64);
        assert_eq!(l.addrinfo_next_offset, std::mem::offset_of!(libc::addrinfo, ai_next) as u64);
        assert_eq!(l.addrinfo_size, std::mem::size_of::<libc::addrinfo>() as u64);
        assert_eq!(l.sol_socket, libc::SOL_SOCKET);
        assert_eq!(l.so_error, libc::SO_ERROR);
        assert_eq!(l.so_reuseaddr, libc::SO_REUSEADDR);
        assert_eq!(l.tcp_nodelay, libc::TCP_NODELAY);
        assert_eq!(l.f_getfl, libc::F_GETFL);
        assert_eq!(l.f_setfl, libc::F_SETFL);
        assert_eq!(l.o_nonblock, libc::O_NONBLOCK);
        assert_eq!(l.retry_codes, [libc::EAGAIN, libc::EWOULDBLOCK, libc::EINPROGRESS, libc::EINTR]);
        #[cfg(target_os = "linux")]
        assert_eq!(l.msg_nosignal, libc::MSG_NOSIGNAL);
    }

    #[cfg(windows)]
    #[test]
    fn the_host_layout_is_the_host_c_layout() {
        let l = SysLayout::host();
        assert_eq!(l.stat_words, (std::mem::size_of::<libc::stat>() as u32).div_ceil(8));
        assert_eq!(l.stat_size_offset, std::mem::offset_of!(libc::stat, st_size) as u64);
        assert_eq!(l.stat_mode_offset, std::mem::offset_of!(libc::stat, st_mode) as u64);
        assert_eq!(l.stat_atime_offset, std::mem::offset_of!(libc::stat, st_atime) as u64);
        assert_eq!(l.stat_mtime_offset, std::mem::offset_of!(libc::stat, st_mtime) as u64);
    }

    /// The tables differ where the platforms do, and only there.
    #[test]
    fn the_platforms_differ_where_their_headers_do() {
        let x86 = SysLayout::new(false, false, false);
        let arm = SysLayout::new(false, false, true);
        assert_ne!(x86.stat_mode_offset, arm.stat_mode_offset);
        let same = |l: SysLayout| SysLayout { stat_words: 0, stat_mode_offset: 0, ..l };
        assert_eq!(same(x86), same(arm));
        let mac_x86 = SysLayout::new(false, true, false);
        assert_eq!(mac_x86, SysLayout::new(false, true, true));
        assert_ne!(mac_x86.sol_socket, x86.sol_socket);
        assert_eq!(SysLayout::new(true, false, false), SysLayout::new(true, false, true));
    }

    /// Every generated platform wrapper verifies and imports only the target's own libc/CRT symbols (issue #336).
    #[test]
    fn platform_wrappers_verify_and_isolate_symbols_per_target() {
        use inkwell::targets::TargetTriple;
        use inkwell::values::AnyValue;

        let windows_only = [
            "_setmode",
            "_isatty",
            "_write",
            "_read",
            "_close",
            "_lseeki64",
            "_commit",
            "_chsize_s",
            "SwitchToThread",
            "_wfopen",
            "_set_abort_behavior",
        ];
        let posix_only = ["isatty", "write", "read", "close", "lseek", "fsync", "ftruncate", "sched_yield", "fopen"];

        for (triple, windows, wasm32) in [
            ("x86_64-pc-windows-msvc", true, false),
            ("aarch64-pc-windows-msvc", true, false),
            ("x86_64-unknown-linux-gnu", false, false),
            ("aarch64-apple-darwin", false, false),
            ("aarch64-linux-android", false, false),
            ("aarch64-apple-ios", false, false),
            ("wasm32-wasip1", false, true),
        ] {
            let cx = Context::create();
            let module = cx.create_module("platform-test");
            module.set_triple(&TargetTriple::create(triple));
            let usize_ty = if wasm32 { cx.i32_type() } else { cx.i64_type() };

            init_stdio(&cx, &module, windows).unwrap();
            isatty(&cx, &module, windows).unwrap();
            write(&cx, &module, usize_ty, windows).unwrap();
            read(&cx, &module, usize_ty, windows).unwrap();
            close(&cx, &module, windows).unwrap();
            lseek(&cx, &module, windows).unwrap();
            fsync(&cx, &module, windows).unwrap();
            ftruncate(&cx, &module, windows).unwrap();
            yield_thread(&cx, &module, windows).unwrap();
            fopen_stream(&cx, &module, windows).unwrap();
            let decode = system_decode_status(&cx, &module, windows).unwrap();
            abort(&cx, &module, windows).unwrap();
            module.verify().unwrap();

            let (expected, forbidden) =
                if windows { (&windows_only[..], &posix_only[..]) } else { (&posix_only[..], &windows_only[..]) };
            for sym in expected {
                assert!(module.get_function(sym).is_some(), "{triple}: missing expected symbol `{sym}`");
            }
            for sym in forbidden {
                assert!(module.get_function(sym).is_none(), "{triple}: unexpected cross-platform symbol `{sym}`");
            }
            assert!(module.get_function("abort").is_some(), "{triple}: missing `abort`");

            let decode_ir = decode.print_to_string().to_string();
            if windows {
                assert!(
                    decode_ir.contains("ret i32 %0"),
                    "{triple}: Windows system status passes through:\n{decode_ir}"
                );
            } else {
                assert!(
                    decode_ir.contains("lshr i32 %0, 8") && decode_ir.contains("and i32"),
                    "{triple}: POSIX system status decodes wait(2) exit byte:\n{decode_ir}"
                );
            }
        }

        // Browser Wasm uses host imports for write and exit, and no native CRT/POSIX symbols.
        let cx = Context::create();
        let module = cx.create_module("browser-platform-test");
        module.set_triple(&TargetTriple::create("wasm32-unknown-unknown"));
        let init = init_stdio(&cx, &module, false).unwrap();
        let w = write(&cx, &module, cx.i32_type(), false).unwrap();
        let ab = abort(&cx, &module, false).unwrap();
        module.verify().unwrap();
        assert!(!init.print_to_string().to_string().contains("@_setmode"));
        assert!(w.print_to_string().to_string().contains("@carrot_host.write("));
        assert!(ab.print_to_string().to_string().contains("@carrot_host.exit(i32 1)"));
        assert!(module.get_function("abort").is_none());
        assert!(module.get_function("_set_abort_behavior").is_none());
    }

    /// The five contracted C-library functions (`atoi`, `strlen`, `fopen`, `system`, `abort`) keep their documented
    /// signatures and attributes across 64-bit native and 32-bit Wasm targets (spec/cross-compilation.md, XC5a).
    #[test]
    fn contracted_libc_signatures_match_target_abi() {
        use inkwell::targets::TargetTriple;

        for (triple, windows, wasm32) in [
            ("x86_64-unknown-linux-gnu", false, false),
            ("x86_64-pc-windows-msvc", true, false),
            ("aarch64-apple-darwin", false, false),
            ("wasm32-wasip1", false, true),
        ] {
            let cx = Context::create();
            let module = cx.create_module("contract-test");
            module.set_triple(&TargetTriple::create(triple));
            let i32_ty = cx.i32_type();
            let ptr_ty = cx.ptr_type(AddressSpace::default());
            let usize_ty = if wasm32 { cx.i32_type() } else { cx.i64_type() };

            assert_eq!(atoi(&cx, &module).get_type(), i32_ty.fn_type(&[ptr_ty.into()], false));
            assert_eq!(strlen(&cx, &module, usize_ty).get_type(), usize_ty.fn_type(&[ptr_ty.into()], false));
            assert_eq!(fopen(&cx, &module).get_type(), ptr_ty.fn_type(&[ptr_ty.into(), ptr_ty.into()], false));
            assert_eq!(system(&cx, &module).get_type(), i32_ty.fn_type(&[ptr_ty.into()], false));

            let ab = abort(&cx, &module, windows).unwrap();
            assert_eq!(ab.get_type(), cx.void_type().fn_type(&[], false));
            let noreturn = Attribute::get_named_enum_kind_id("noreturn");
            assert!(
                ab.get_enum_attribute(AttributeLoc::Function, noreturn).is_some(),
                "{triple}: carrot_plat_abort must be noreturn"
            );
            module.verify().unwrap();
        }
    }

    /// `runtime.rs` must route all platform-variant and contracted syscalls through `platform.rs` instead of calling
    /// `libc(...)` directly (regression guard for issue #336).
    #[test]
    fn runtime_does_not_bypass_the_platform_layer() {
        let runtime_src = include_str!("runtime.rs");
        let prod = runtime_src.split("#[cfg(test)]").next().expect("runtime.rs has production code");
        for sym in [
            "_write",
            "write",
            "_setmode",
            "_isatty",
            "isatty",
            "_read",
            "read",
            "_close",
            "close",
            "_lseeki64",
            "lseek",
            "_commit",
            "fsync",
            "_chsize_s",
            "ftruncate",
            "_set_abort_behavior",
            "abort",
            "SwitchToThread",
            "sched_yield",
            "_wfopen",
            "fopen",
            "atoi",
            "strlen",
            "system",
        ] {
            let needle = format!("libc(self.module, \"{sym}\"");
            assert!(!prod.contains(&needle), "runtime.rs bypasses platform.rs via `{needle}`");
            let needle_mod = format!("libc(module, \"{sym}\"");
            assert!(!prod.contains(&needle_mod), "runtime.rs bypasses platform.rs via `{needle_mod}`");
        }
    }
}
