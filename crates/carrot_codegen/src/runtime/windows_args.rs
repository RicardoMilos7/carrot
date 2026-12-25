//! Windows' CRT passes legacy code-page bytes to `main`. Read the original UTF-16 command line instead.
//! The normal entry point stays unchanged, including for console-free GUI executables.

use super::{Gen, GenResult, Helpers, IntPredicate, libc, llvm_err};
use inkwell::values::FunctionValue;

impl<'ctx> Gen<'ctx, '_> {
    /// Build the same owned List<String> as the other targets, but parse and copy wide arguments.
    pub(super) fn windows_args(&mut self, h: &Helpers<'ctx>) -> GenResult<FunctionValue<'ctx>> {
        let (ptr, word, int) = (self.ptr_ty, self.usize_ty, self.i32());
        let get = libc(self.module, "GetCommandLineW", ptr.fn_type(&[], false));
        let parse = libc(self.module, "CommandLineToArgvW", ptr.fn_type(&[ptr.into(), ptr.into()], false));
        let release = libc(self.module, "LocalFree", ptr.fn_type(&[ptr.into()], false));
        let convert = libc(
            self.module,
            "WideCharToMultiByte",
            int.fn_type(
                &[int.into(), int.into(), ptr.into(), int.into(), ptr.into(), int.into(), ptr.into(), ptr.into()],
                false,
            ),
        );

        let f = self.function("carrot_rt_args", self.cx.void_type().fn_type(&[ptr.into()], false));
        let out = Self::ptr_param(f, 0);
        let count = self.b.build_alloca(int, "args.count").map_err(llvm_err)?;
        let index = self.b.build_alloca(word, "args.index").map_err(llvm_err)?;
        let raw = self.call(get, &[])?.expect("GetCommandLineW returns the process command line").into_pointer_value();
        let argv = self.call(parse, &[raw.into(), count.into()])?.expect("wide argument vector").into_pointer_value();
        let init = self.block(f, "args.init");
        let bad = self.block(f, "args.error");
        let null = self.b.build_is_null(argv, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(null, bad, init).map_err(llvm_err)?;
        self.b.position_at_end(init);
        let argc = self.b.build_load(int, count, "").map_err(llvm_err)?.into_int_value();
        let n = self.b.build_int_z_extend(argc, word, "argc").map_err(llvm_err)?;
        let bytes = self
            .b
            .build_int_mul(n, word.const_int(3 * u64::from(word.get_bit_width() / 8), false), "")
            .map_err(llvm_err)?;
        let base = self.call_rt_alloc(bytes)?;
        self.b.build_store(index, word.const_zero()).map_err(llvm_err)?;
        let head = self.block(f, "args.head");
        let body = self.block(f, "args.body");
        let fill = self.block(f, "args.fill");
        let store = self.block(f, "args.store");
        let done = self.block(f, "args.done");
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(head);
        let i = self.b.build_load(word, index, "").map_err(llvm_err)?.into_int_value();
        let more = self.b.build_int_compare(IntPredicate::ULT, i, n, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(more, body, done).map_err(llvm_err)?;
        self.b.position_at_end(body);
        let slot = unsafe { self.b.build_in_bounds_gep(ptr, argv, &[i], "args.slot") }.map_err(llvm_err)?;
        let wide = self.b.build_load(ptr, slot, "").map_err(llvm_err)?.into_pointer_value();
        // -1 includes the terminator, so even an empty argument has a nonzero byte count. CP_UTF8
        // with zero flags replaces an isolated surrogate with U+FFFD; never drop or renumber an argument.
        let mut params = [
            int.const_int(65001, false).into(),
            int.const_zero().into(),
            wide.into(),
            int.const_all_ones().into(),
            ptr.const_null().into(),
            int.const_zero().into(),
            ptr.const_null().into(),
            ptr.const_null().into(),
        ];
        let needed = self.call(convert, &params)?.expect("UTF-8 byte count").into_int_value();
        let failed = self.b.build_int_compare(IntPredicate::EQ, needed, int.const_zero(), "").map_err(llvm_err)?;
        self.b.build_conditional_branch(failed, bad, fill).map_err(llvm_err)?;
        self.b.position_at_end(fill);
        let size = self.b.build_int_z_extend(needed, word, "").map_err(llvm_err)?;
        let scratch = self.call_rt_alloc(size)?;
        params[4] = scratch.into();
        params[5] = needed.into();
        let written = self.call(convert, &params)?.expect("written byte count").into_int_value();
        let ok = self.b.build_int_compare(IntPredicate::EQ, written, needed, "").map_err(llvm_err)?;
        self.b.build_conditional_branch(ok, store, bad).map_err(llvm_err)?;
        self.b.position_at_end(store);
        let len = self.b.build_int_sub(size, word.const_int(1, false), "").map_err(llvm_err)?;
        let elem =
            unsafe { self.b.build_in_bounds_gep(self.string_ty, base, &[i], "args.string") }.map_err(llvm_err)?;
        self.call(h.alloc_string, &[elem.into(), scratch.into(), len.into()])?;
        self.call_rt_free(scratch)?;
        let next = self.b.build_int_add(i, word.const_int(1, false), "").map_err(llvm_err)?;
        self.b.build_store(index, next).map_err(llvm_err)?;
        self.b.build_unconditional_branch(head).map_err(llvm_err)?;
        self.b.position_at_end(done);
        // The pointer vector and all its UTF-16 strings belong to a single LocalAlloc block.
        self.call(release, &[argv.into()])?;
        self.store_string_list(out, base, n, n)?;
        self.b.build_return(None).map_err(llvm_err)?;
        self.b.position_at_end(bad);
        self.write_const(h.write_all, 2, b"panic: cannot read the Windows command line\n")?;
        self.call(h.die, &[])?;
        self.b.build_unreachable().map_err(llvm_err)?;
        Ok(f)
    }
}
