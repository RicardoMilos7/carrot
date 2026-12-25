//! Single-object Windows AOT output. The bare scalar backend only prints known literals,
//! so the caller supplies both encodings and this writer only chooses the appropriate one.
//! The larger canonical runtime, which handles dynamic strings, is not required here.

use super::{
    AbiParam, FuncId, FunctionBuilder, FunctionBuilderContext, InstBuilder, Linkage, MemFlags, Module, ir, scalar_slot,
    types,
};
use ir::condcodes::IntCC;

pub(super) fn windows_literal_writer<M: Module>(module: &mut M) -> Result<FuncId, String> {
    let ptr = module.target_config().pointer_type();
    let int = types::I32;
    let mut import = |name, params: &[ir::Type], ret| {
        let mut s = module.make_signature();
        s.params.extend(params.iter().copied().map(AbiParam::new));
        s.returns.push(AbiParam::new(ret));
        module.declare_function(name, Linkage::Import, &s).map_err(|e| e.to_string())
    };
    let get = import("GetStdHandle", &[int], ptr)?;
    let mode = import("GetConsoleMode", &[ptr, ptr], int)?;
    let file = import("WriteFile", &[ptr, ptr, int, ptr, ptr], int)?;
    let console = import("WriteConsoleW", &[ptr, ptr, int, ptr, ptr], int)?;

    let mut sig = module.make_signature();
    sig.params.extend([int, ptr, ptr, ptr, ptr].map(AbiParam::new));
    let writer =
        module.declare_function("carrot.cranelift.write_literal", Linkage::Local, &sig).map_err(|e| e.to_string())?;
    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    let mut front = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut ctx.func, &mut front);
    let entry = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let [fd, bytes, nbytes, wide, nunits]: [_; 5] = b.block_params(entry).try_into().unwrap();
    // STD_OUTPUT_HANDLE = -11, STD_ERROR_HANDLE = -12. Probe the actual handle each call.
    let ten = b.ins().iconst(int, -10);
    let handle_id = b.ins().isub(ten, fd);
    let get = module.declare_func_in_func(get, b.func);
    let call = b.ins().call(get, &[handle_id]);
    let h = b.inst_results(call)[0];
    let out = scalar_slot(&mut b, ptr, int);
    let mode = module.declare_func_in_func(mode, b.func);
    let call = b.ins().call(mode, &[h, out]);
    let is_console = b.inst_results(call)[0];
    let raw = b.create_block();
    let text = b.create_block();
    let done = b.create_block();
    b.ins().brif(is_console, text, &[], raw, &[]);
    for (block, wide, mut address, mut left, sink) in
        [(raw, false, bytes, nbytes, file), (text, true, wide, nunits, console)]
    {
        b.switch_to_block(block);
        let head = b.create_block();
        let body = b.create_block();
        let next = b.create_block();
        b.append_block_param(head, ptr);
        b.append_block_param(head, ptr);
        b.ins().jump(head, &[address.into(), left.into()]);
        b.switch_to_block(head);
        address = b.block_params(head)[0];
        left = b.block_params(head)[1];
        b.ins().brif(left, body, &[], done, &[]);
        b.switch_to_block(body);
        let maximum = b.ins().iconst(ptr, if wide { 8192 } else { 0x4000_0000 });
        let large = b.ins().icmp(IntCC::UnsignedGreaterThan, left, maximum);
        let mut take = b.ins().select(large, maximum, left);
        if wide {
            // Do not intentionally cut a surrogate pair at a chunk boundary.
            let last = b.ins().ishl_imm(take, 1);
            let end = b.ins().iadd(address, last);
            let unit = b.ins().load(types::I16, MemFlags::trusted(), end, -2);
            let prefix = b.ins().band_imm(unit, 0xfc00);
            let high = b.ins().icmp_imm(IntCC::Equal, prefix, 0xd800);
            let trim = b.ins().band(large, high);
            let trim = b.ins().uextend(ptr, trim);
            take = b.ins().isub(take, trim);
        }
        let count = b.ins().ireduce(int, take);
        let reserved = b.ins().iconst(ptr, 0);
        let sink = module.declare_func_in_func(sink, b.func);
        let r = b.ins().call(sink, &[h, address, count, out, reserved]);
        let ok = b.inst_results(r)[0];
        b.ins().brif(ok, next, &[], done, &[]);
        b.switch_to_block(next);
        let wrote = b.ins().load(int, MemFlags::trusted(), out, 0);
        let good = b.ins().icmp_imm(IntCC::NotEqual, wrote, 0);
        let bounded = b.ins().icmp(IntCC::UnsignedLessThanOrEqual, wrote, count);
        let progress = b.ins().band(good, bounded);
        let delta = b.ins().uextend(ptr, wrote);
        let advance = if wide { b.ins().ishl_imm(delta, 1) } else { delta };
        let addr = b.ins().iadd(address, advance);
        let remain = b.ins().isub(left, delta);
        b.ins().brif(progress, head, &[addr.into(), remain.into()], done, &[]);
    }
    b.switch_to_block(done);
    b.ins().return_(&[]);
    b.seal_all_blocks();
    b.finalize();
    module.define_function(writer, &mut ctx).map_err(|e| e.to_string())?;
    Ok(writer)
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::cranelift::{JITBuilder, JITModule, Output, default_libcall_names, native_isa};
    use std::cell::RefCell;

    #[derive(Default)]
    struct Capture {
        console: bool,
        limit: usize,
        calls: usize,
        fail: bool,
        raw: Vec<u8>,
        wide: Vec<u16>,
        wide_chunks: Vec<usize>,
    }

    thread_local! { static CAPTURE: RefCell<Capture> = RefCell::default(); }

    extern "C" fn get(id: i32) -> usize {
        match id {
            -11 => 1,
            -12 => 2,
            _ => 0,
        }
    }

    unsafe extern "C" fn mode(h: usize, out: *mut u32) -> i32 {
        if h != 1 && h != 2 {
            return 0;
        }
        unsafe { out.write(0) };
        CAPTURE.with_borrow(|s| i32::from(s.console))
    }

    unsafe extern "C" fn file(h: usize, data: *const u8, len: u32, out: *mut u32, reserved: usize) -> i32 {
        CAPTURE.with_borrow_mut(|s| {
            s.calls += 1;
            if s.console || s.fail || h != 1 || reserved != 0 {
                return 0;
            }
            let n = (len as usize).min(s.limit);
            s.raw.extend_from_slice(unsafe { std::slice::from_raw_parts(data, n) });
            unsafe { out.write(n as u32) };
            1
        })
    }

    unsafe extern "C" fn console(h: usize, data: *const u16, len: u32, out: *mut u32, reserved: usize) -> i32 {
        CAPTURE.with_borrow_mut(|s| {
            s.calls += 1;
            if !s.console || s.fail || h != 2 || reserved != 0 {
                return 0;
            }
            let n = (len as usize).min(s.limit);
            s.wide_chunks.push(n);
            s.wide.extend_from_slice(unsafe { std::slice::from_raw_parts(data, n) });
            unsafe { out.write(n as u32) };
            1
        })
    }

    #[test]
    fn writer_handles_unicode_redirection_chunk_boundaries_and_partial_progress() {
        // Execute the actual generated writer with mocked Win32 calls. The COFF test separately verifies
        // real Windows calling conventions and relocations; the Windows driver fixture links/runs the PE.
        let mut builder = JITBuilder::with_isa(native_isa(Output::Jit).unwrap(), default_libcall_names());
        for (name, f) in [
            ("GetStdHandle", get as *const u8),
            ("GetConsoleMode", mode as *const u8),
            ("WriteFile", file as *const u8),
            ("WriteConsoleW", console as *const u8),
        ] {
            builder.symbol(name, f);
        }
        let mut module = JITModule::new(builder);
        let id = windows_literal_writer(&mut module).unwrap();
        module.finalize_definitions().unwrap();
        let write: unsafe extern "C" fn(i32, *const u8, usize, *const u16, usize) =
            unsafe { std::mem::transmute(module.get_finalized_function(id)) };
        let text = format!("{}🥕é日本\0\n", "x".repeat(8191));
        let wide: Vec<_> = text.encode_utf16().collect();
        let call = |fd| unsafe { write(fd, text.as_ptr(), text.len(), wide.as_ptr(), wide.len()) };
        for is_console in [false, true] {
            let fd = if is_console { 2 } else { 1 };
            for limit in [usize::MAX, 17] {
                CAPTURE.with_borrow_mut(|s| *s = Capture { console: is_console, limit, ..Default::default() });
                call(fd);
                CAPTURE.with_borrow(|s| {
                    if is_console {
                        assert_eq!(s.wide, wide);
                        assert!(s.raw.is_empty());
                        if limit == usize::MAX {
                            assert_eq!(s.wide_chunks[0], 8191, "don't split the supplementary scalar");
                        }
                    } else {
                        assert_eq!(s.raw, text.as_bytes());
                        assert!(s.wide.is_empty());
                    }
                    if limit == 17 {
                        assert!(s.calls > 1, "short writes must advance, then retry");
                    }
                });
            }
            for fail in [true, false] {
                CAPTURE.with_borrow_mut(|s| *s = Capture { console: is_console, limit: 0, fail, ..Default::default() });
                call(fd);
                CAPTURE.with_borrow(|s| assert_eq!(s.calls, 1, "errors and zero progress must stop"));
            }
        }
        unsafe { module.free_memory() };
    }
}
