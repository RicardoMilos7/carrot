//! The task runtime's primitives (`spec/tasks.md`, TK2), written as LLVM IR text and linked into the program the first
//! time one is used.
//!
//! `taskrt/unix.ll` and `taskrt/windows.ll` define the same functions: threads, locks, execution contexts, the two
//! slots the scheduler keeps, and the spin lock for one-time initialization. A context switch on Unix is a few
//! instructions of assembly per architecture, added to the module as inline assembly; Windows uses fibers. The
//! scheduler itself is Carrot code in `std/src/task.ct`.
//!
//! The IR is parsed and linked rather than built with the builder because it is long and mostly straight-line calls:
//! as text it reads like the C it stands for.

use crate::emit::GenResult;
use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use inkwell::module::{Linkage, Module};

const UNIX_IR: &str = include_str!("taskrt/unix.ll");
const WINDOWS_IR: &str = include_str!("taskrt/windows.ll");
/// The reactor of `spec/io.md` (IO2): epoll on Linux, kqueue on macOS, and a completion port with per-socket AFD
/// polls on Windows. Each defines the same `carrot_rt_io_*` functions and the helper pool.
const EPOLL_IR: &str = include_str!("taskrt/reactor_epoll.ll");
const KQUEUE_IR: &str = include_str!("taskrt/reactor_kqueue.ll");
const IOCP_IR: &str = include_str!("taskrt/reactor_iocp.ll");

/// The size of the guard region below a task stack, in bytes. A fault inside it is a stack overflow
/// (`carrot_rt_stack_overflow` compares the fault address with the running stack's low end).
pub(crate) const GUARD: u64 = 65536;

/// Links the task runtime into `module` for the target named by `triple`. Every function it defines becomes
/// internal, so an unused one does not stay in the binary of an optimized build.
/// With `weak`, the context switch's symbols are weak definitions: each codegen unit that uses the task runtime has
/// its own copy of it, and the linker keeps one (`split.rs`, issue #1483).
pub(crate) fn link<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, triple: &str, weak: bool) -> GenResult<()> {
    let windows = triple.contains("windows");
    let darwin = triple.contains("darwin") || triple.contains("apple");
    let aarch64 = triple.starts_with("aarch64") || triple.starts_with("arm64");
    let android = triple.contains("-linux-android");
    let mut text = if windows { WINDOWS_IR.to_string() } else { UNIX_IR.to_string() };
    if !windows {
        let (map_flags, ss_size, nproc) = if darwin {
            // MAP_PRIVATE | MAP_ANON | MAP_NORESERVE; `stack_t` is { sp, size, flags }; _SC_NPROCESSORS_ONLN.
            (0x1042u32, 8u32, 58u32)
        } else {
            // MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE | MAP_STACK; { sp, flags, size }; _SC_NPROCESSORS_ONLN.
            // The Linux kernel constants match bionic, but _SC_NPROCESSORS_ONLN does not.
            (0x24022, 16, if android { 97 } else { 84 })
        };
        text = text
            .replace("@MAP_FLAGS@", &map_flags.to_string())
            .replace("@SS_SIZE@", &ss_size.to_string())
            .replace("@SC_NPROC@", &nproc.to_string())
            .replace("@INIT_FRAME@", if aarch64 { INIT_FRAME_AARCH64 } else { INIT_FRAME_X86_64 });
    }
    link_text(cx, module, &text, "carrot_taskrt")?;
    let reactor = if windows {
        IOCP_IR.to_string()
    } else if darwin {
        KQUEUE_IR.to_string()
    } else {
        // Linux and Android share the kernel epoll ABI: x86-64 uses a packed record;
        // AArch64 needs a naturally aligned 64-bit token and a 16-byte stride.
        let (size, data_offset) = if aarch64 { (16, 8) } else { (12, 4) };
        EPOLL_IR
            .replace("@EPOLL_EVENT_SIZE@", &size.to_string())
            .replace("@EPOLL_EVENT_DATA@", &data_offset.to_string())
            .replace("@EPOLL_EVENT_BUFFER@", &(64 * size).to_string())
            .replace("@SC_NPROC@", if android { "97" } else { "84" })
    };
    link_text(cx, module, &reactor, "carrot_reactor")?;
    if !windows {
        // The module has no other inline assembly, so setting it does not replace anything.
        module.set_inline_assembly(&switch_asm(darwin, aarch64, weak));
    }
    for function in module.get_functions() {
        if function.count_basic_blocks() > 0 && function.get_name().to_bytes().starts_with(b"carrot_rt_") {
            // Only the task runtime's own definitions are touched: the main runtime's are already internal.
            if function.get_linkage() == Linkage::External {
                function.set_linkage(Linkage::Internal);
            }
        }
    }
    Ok(())
}

/// Parses `text` as a module and links it into `module`.
fn link_text<'ctx>(cx: &'ctx Context, module: &Module<'ctx>, text: &str, name: &str) -> GenResult<()> {
    let buffer = MemoryBuffer::create_from_memory_range_copy(text.as_bytes(), name);
    let part = cx.create_module_from_ir(buffer).map_err(|e| format!("the {name} IR is invalid: {e}"))?;
    part.set_triple(&module.get_triple());
    part.set_data_layout(&module.get_data_layout());
    module.link_in_module(part).map_err(|e| format!("linking {name} failed: {e}"))
}

/// The initial frame of a new x86-64 context: the six callee-saved registers `ctx_asm_switch` pops, then the return
/// address. `r13` holds the entry function and `r12` its argument for `ctx_boot`.
const INIT_FRAME_X86_64: &str = "  %sp = getelementptr i8, ptr %top, i64 -56
  %f_entry = getelementptr i8, ptr %sp, i64 16
  store ptr @carrot_rt_ctx_entry, ptr %f_entry
  %f_arg = getelementptr i8, ptr %sp, i64 24
  store ptr %e, ptr %f_arg
  %f_ret = getelementptr i8, ptr %sp, i64 48
  store ptr @carrot_rt_ctx_boot, ptr %f_ret";

/// The initial frame of a new arm64 context: `x19` holds the argument, `x20` the entry function, and `x30` the
/// address `ret` continues at.
const INIT_FRAME_AARCH64: &str = "  %sp = getelementptr i8, ptr %top, i64 -176
  store ptr %e, ptr %sp
  %f_entry = getelementptr i8, ptr %sp, i64 8
  store ptr @carrot_rt_ctx_entry, ptr %f_entry
  %f_ret = getelementptr i8, ptr %sp, i64 88
  store ptr @carrot_rt_ctx_boot, ptr %f_ret";

/// The module's inline assembly, which is the context switch and the first-run stub: `ctx_asm_switch(from, to)` saves
/// the callee-saved registers on the running stack, stores the stack pointer in `from`, and continues `to`;
/// `ctx_boot` is where a new context first runs, and it tells the unwinder the stack ends there.
fn switch_asm(darwin: bool, aarch64: bool, weak: bool) -> String {
    let underscore = if darwin { "_" } else { "" };
    let mut asm = String::new();
    let function = |name: &str| match (darwin, weak) {
        (true, false) => format!(".globl {underscore}{name}\n.p2align 4\n{underscore}{name}:\n"),
        (true, true) => {
            format!(".globl {underscore}{name}\n.weak_definition {underscore}{name}\n.p2align 4\n{underscore}{name}:\n")
        }
        (false, false) => format!(".globl {name}\n.type {name},@function\n.p2align 4\n{name}:\n"),
        (false, true) => format!(".weak {name}\n.type {name},@function\n.p2align 4\n{name}:\n"),
    };
    asm.push_str(".text\n");
    if aarch64 {
        asm.push_str(&function("carrot_rt_ctx_asm_switch"));
        asm.push_str(
            "    sub sp, sp, #176
    stp x19, x20, [sp, #0]
    stp x21, x22, [sp, #16]
    stp x23, x24, [sp, #32]
    stp x25, x26, [sp, #48]
    stp x27, x28, [sp, #64]
    stp x29, x30, [sp, #80]
    stp d8, d9, [sp, #96]
    stp d10, d11, [sp, #112]
    stp d12, d13, [sp, #128]
    stp d14, d15, [sp, #144]
    mov x9, sp
    str x9, [x0]
    ldr x9, [x1]
    mov sp, x9
    ldp x19, x20, [sp, #0]
    ldp x21, x22, [sp, #16]
    ldp x23, x24, [sp, #32]
    ldp x25, x26, [sp, #48]
    ldp x27, x28, [sp, #64]
    ldp x29, x30, [sp, #80]
    ldp d8, d9, [sp, #96]
    ldp d10, d11, [sp, #112]
    ldp d12, d13, [sp, #128]
    ldp d14, d15, [sp, #144]
    add sp, sp, #176
    ret
",
        );
        asm.push_str(&function("carrot_rt_ctx_boot"));
        asm.push_str(
            "    .cfi_startproc
    .cfi_undefined x30
    mov x0, x19
    blr x20
    brk #0
    .cfi_endproc
",
        );
    } else {
        asm.push_str(&function("carrot_rt_ctx_asm_switch"));
        asm.push_str(
            "    pushq %rbp
    pushq %rbx
    pushq %r12
    pushq %r13
    pushq %r14
    pushq %r15
    movq %rsp, (%rdi)
    movq (%rsi), %rsp
    popq %r15
    popq %r14
    popq %r13
    popq %r12
    popq %rbx
    popq %rbp
    ret
",
        );
        asm.push_str(&function("carrot_rt_ctx_boot"));
        asm.push_str(
            "    .cfi_startproc
    .cfi_undefined rip
    movq %r12, %rdi
    callq *%r13
    ud2
    .cfi_endproc
",
        );
    }
    asm
}

#[cfg(test)]
mod tests {
    use super::*;

    /// XNU stops processing a changelist at the first unreported error. Model its behavior
    /// so all CI hosts exercise the exact Darwin deletion IR, including missing filters and EINTR.
    #[test]
    fn kqueue_timeout_removes_writable_filter_even_when_read_filter_is_missing() {
        use inkwell::OptimizationLevel;
        use inkwell::targets::{InitializationConfig, Target};
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicI32, Ordering};

        // Bit 0 is EVFILT_READ, bit 1 EVFILT_WRITE. The mock intentionally does not
        // process later changes after reporting the first ENOENT.
        #[derive(Default)]
        struct Filters {
            installed: u8,
            interrupt_once: u8,
            attempts: [u8; 2],
        }
        static FILTERS: Mutex<Filters> = Mutex::new(Filters { installed: 0, interrupt_once: 0, attempts: [0; 2] });
        static ERRNO: AtomicI32 = AtomicI32::new(0);

        extern "C" fn errno() -> *mut i32 {
            ERRNO.as_ptr()
        }

        extern "C" fn unexpected_delete_error() -> ! {
            std::process::abort()
        }

        extern "C" fn kevent(
            _queue: i32,
            changes: *const u8,
            count: i32,
            _events: *mut u8,
            _capacity: i32,
            _timeout: *const u8,
        ) -> i32 {
            let mut filters = FILTERS.lock().unwrap();
            for index in 0..count {
                // SAFETY: the tested IR provides count complete 32-byte Darwin kevent records.
                let event = unsafe { changes.add(index as usize * 32) };
                let filter = unsafe { event.add(8).cast::<i16>().read_unaligned() };
                let slot = if filter == -1 { 0 } else { 1 };
                let bit = 1u8 << slot;
                filters.attempts[slot] += 1;
                if filters.interrupt_once & bit != 0 {
                    filters.interrupt_once &= !bit;
                    ERRNO.store(4, Ordering::Relaxed); // EINTR
                    return -1;
                }
                if filters.installed & bit == 0 {
                    ERRNO.store(2, Ordering::Relaxed); // ENOENT
                    return -1;
                }
                filters.installed &= !bit;
            }
            0
        }

        Target::initialize_native(&InitializationConfig::default()).unwrap();
        let cx = Context::create();
        let text = KQUEUE_IR.replace("\r\n", "\n");
        // Isolate the actual deletion routines from platform imports (kqueue, pthreads, etc.).
        let (_, watch) = text.split_once("define i32 @carrot_rt_io_watch(").unwrap();
        let (_, after_watch) = watch.split_once("\n}\n").unwrap();
        let (unwatch, _) = after_watch.split_once("define ptr @carrot_rt_io_poll(").unwrap();
        let ir = format!(
            "%Reactor = type {{ i32 }}\ndeclare i32 @kevent(i32, ptr, i32, ptr, i32, ptr)\n\
             declare ptr @__error()\ndeclare void @abort()\n\
             declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)\n{unwatch}"
        );
        // The modeled calls must not resolve against the host libc's real Darwin entry points.
        // Rename only the external symbols, leaving the runtime's actual argument and branch IR intact.
        let ir = ir
            .replace("@kevent(", "@model_kevent(")
            .replace("@__error(", "@model_errno(")
            .replace("@abort(", "@model_abort(");
        let bytes = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "kqueue-unwatch");
        let module = cx.create_module_from_ir(bytes).unwrap();
        module.verify().unwrap();
        let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
        engine.add_global_mapping(&module.get_function("model_kevent").unwrap(), kevent as *const () as usize);
        engine.add_global_mapping(&module.get_function("model_errno").unwrap(), errno as *const () as usize);
        engine.add_global_mapping(
            &module.get_function("model_abort").unwrap(),
            unexpected_delete_error as *const () as usize,
        );
        type Unwatch = unsafe extern "C" fn(*mut i32, i64);
        // SAFETY: the isolated module has this exact entry ABI and accesses only the first Reactor field.
        let unwatch = unsafe { engine.get_function::<Unwatch>("carrot_rt_io_unwatch") }.unwrap();
        for installed in 0..=3 {
            for interrupted in 0..=3 {
                *FILTERS.lock().unwrap() = Filters { installed, interrupt_once: interrupted, ..Filters::default() };
                let mut queue = 7;
                unsafe { unwatch.call(&mut queue, 42) };
                let filters = FILTERS.lock().unwrap();
                assert_eq!(filters.installed, 0, "timeout must remove all registrations (initial {installed})");
                assert_eq!(filters.attempts, [1 + (interrupted & 1), 1 + ((interrupted >> 1) & 1)]);
            }
        }
    }

    /// A thread that ends frees its alternate signal stack, after it put back the one it had before (issue #2157). The
    /// calls are mocked, so every CI host checks both layouts of `stack_t`.
    #[test]
    fn a_unix_thread_restores_and_frees_its_signal_stack() {
        use inkwell::OptimizationLevel;
        use inkwell::targets::{InitializationConfig, Target};
        use std::sync::Mutex;

        #[derive(Default, Debug, PartialEq)]
        struct Calls {
            allocated: usize,
            freed: Vec<usize>,
            // The base and the size of each stack that was set.
            set: Vec<(usize, u64)>,
            size_at: usize,
            refused: bool,
        }
        static CALLS: Mutex<Calls> =
            Mutex::new(Calls { allocated: 0, freed: Vec::new(), set: Vec::new(), size_at: 0, refused: false });

        const STACK: usize = 0x1000;
        extern "C" fn malloc(_size: u64) -> usize {
            CALLS.lock().unwrap().allocated += 1;
            STACK
        }
        extern "C" fn free(at: usize) {
            CALLS.lock().unwrap().freed.push(at);
        }
        extern "C" fn sigaltstack(new: *const u8, old: *mut u8) -> i32 {
            let mut calls = CALLS.lock().unwrap();
            if calls.refused {
                return -1;
            }
            let size_at = calls.size_at;
            // SAFETY: the tested IR passes a complete 24-byte `stack_t`, and one or none to fill in.
            unsafe {
                calls.set.push((new.cast::<usize>().read(), new.add(size_at).cast::<u64>().read()));
                if !old.is_null() {
                    old.write_bytes(0, 24);
                }
            }
            0
        }
        extern "C" fn body(_env: usize, _run: bool) {
            assert!(CALLS.lock().unwrap().freed.iter().all(|at| *at != STACK), "the stack was freed too early");
        }

        Target::initialize_native(&InitializationConfig::default()).unwrap();
        let text = UNIX_IR.replace("\r\n", "\n");
        let (_, main) = text.split_once("define ptr @carrot_rt_thread_main(").unwrap();
        let (main, _) = main.split_once("\n}\n").unwrap();
        // `ss_size` is after the flags on Linux and before them on Darwin.
        for size_at in [16, 8] {
            let ir = format!(
                "declare ptr @malloc(i64)\ndeclare void @free(ptr)\ndeclare i32 @sigaltstack(ptr, ptr)\n\
                 define ptr @carrot_rt_thread_main({main}\n}}\n"
            )
            .replace("@SS_SIZE@", &size_at.to_string())
            .replace("@malloc(", "@model_malloc(")
            .replace("@free(", "@model_free(")
            .replace("@sigaltstack(", "@model_sigaltstack(");
            let cx = Context::create();
            let bytes = MemoryBuffer::create_from_memory_range_copy(ir.as_bytes(), "thread-main");
            let module = cx.create_module_from_ir(bytes).unwrap();
            module.verify().unwrap();
            let engine = module.create_jit_execution_engine(OptimizationLevel::Default).unwrap();
            for (name, at) in [
                ("model_malloc", malloc as *const () as usize),
                ("model_free", free as *const () as usize),
                ("model_sigaltstack", sigaltstack as *const () as usize),
            ] {
                engine.add_global_mapping(&module.get_function(name).unwrap(), at);
            }
            type Main = unsafe extern "C" fn(*const usize) -> usize;
            // SAFETY: the isolated module has this exact entry ABI and reads two pointers from its argument.
            let main = unsafe { engine.get_function::<Main>("carrot_rt_thread_main") }.unwrap();
            for refused in [false, true] {
                *CALLS.lock().unwrap() = Calls { size_at, refused, ..Calls::default() };
                let argument = [body as *const () as usize, 0];
                unsafe { main.call(argument.as_ptr()) };
                let calls = CALLS.lock().unwrap();
                assert_eq!(calls.allocated, 1);
                assert_eq!(calls.freed, [argument.as_ptr() as usize, STACK], "refused: {refused}");
                let set: &[(usize, u64)] = if refused { &[] } else { &[(STACK, 65536), (0, 65536)] };
                assert_eq!(calls.set, set);
            }
        }
    }

    /// The Windows stack-overflow filter runs on what is left of the overflowing stack. A task runs on a fiber on a
    /// worker thread, neither of which is the main thread that reserves a guarantee in `runtime.rs`, so each must
    /// reserve its own or `panic: stack overflow` is sometimes never written
    /// (`s2_tasks/stack_overflow_aborts` was flaky on Windows).
    #[test]
    fn windows_workers_and_fibers_reserve_a_stack_guarantee() {
        let text = WINDOWS_IR.replace("\r\n", "\n");
        let body = |name: &str| {
            let start = text.find(&format!("define {name}")).unwrap_or_else(|| panic!("{name} is defined"));
            let end = text[start..].find("\n}\n").expect("the function ends") + start;
            text[start..end].to_string()
        };
        let reserve = "call void @carrot_rt_reserve_stack_guarantee()";
        assert!(body("i32 @carrot_rt_thread_main").contains(reserve), "a worker thread reserves a guarantee");
        assert!(body("void @carrot_rt_ctx_entry").contains(reserve), "a task fiber reserves a guarantee");
        assert!(body("void @carrot_rt_reserve_stack_guarantee").contains("store i32 65536"), "it asks for 64 KiB");
    }
}
