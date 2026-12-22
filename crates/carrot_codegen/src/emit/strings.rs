//! Strings, string literals, and slices.

use super::fallible::TRY_OK;
use super::place::is_lvalue;
use super::{Codegen, GenResult, Mode, llvm_err, undef};
use carrot_diag::Span;
use carrot_tir::{self as tir, Method, Ty};
use inkwell::AddressSpace;
use inkwell::IntPredicate;
use inkwell::module::Linkage;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue, StructValue};

/// The three words of a `String` at a place: its fields and their loaded values.
struct Text<'ctx> {
    addr: PointerValue<'ctx>,
    data: PointerValue<'ctx>,
    len: IntValue<'ctx>,
    cap: IntValue<'ctx>,
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    pub(super) fn make_str(
        &mut self,
        ptr: BasicValueEnum<'ctx>,
        len: BasicValueEnum<'ctx>,
    ) -> GenResult<StructValue<'ctx>> {
        let s = undef(self.str_ty.into()).into_struct_value();
        let s = self.builder.build_insert_value(s, ptr, 0, "").map_err(llvm_err)?;
        Ok(self.builder.build_insert_value(s, len, 1, "").map_err(llvm_err)?.into_struct_value())
    }

    /// A `str` constant pointing to a private global holding the bytes (no terminating NUL).
    pub(super) fn str_literal(&mut self, bytes: &[u8]) -> StructValue<'ctx> {
        if let Some(s) = self.str_literals.get(bytes) {
            return *s;
        }
        let data = self.cx.const_string(bytes, false);
        // Named by what it holds, not by how many came before it: a unit's module then stays the same when an edit
        // elsewhere adds or removes a literal, and its cached object is reused (`spec/target.md`, TG12, issue #1483).
        let global =
            self.module.add_global(data.get_type(), None, &format!("str.{:016x}", crate::split::stable_hash(bytes)));
        global.set_initializer(&data);
        global.set_constant(true);
        global.set_linkage(Linkage::Private);
        global.set_unnamed_addr(true);
        let len = self.usize_ty.const_int(bytes.len() as u64, false);
        let s = self.str_ty.const_named_struct(&[global.as_pointer_value().into(), len.into()]);
        self.str_literals.insert(bytes.to_vec(), s);
        s
    }

    /// The pointer and length of a `str`, `String`, `List<T>`, or `[T]` value. A `String` or `List` that is not a
    /// place is recorded as a temporary of the statement, so its buffer outlives the view until the statement
    /// ends and is freed then (DR5).
    pub(super) fn view_parts(&mut self, e: &'a tir::Expr) -> GenResult<(BasicValueEnum<'ctx>, BasicValueEnum<'ctx>)> {
        if e.ty == Ty::String {
            let addr = self.place_ptr(e)?.ok_or("String needs storage")?;
            return self.parts_at(addr, &Ty::String);
        }
        let ty = e.ty.clone();
        let lvalue = is_lvalue(e);
        let v = self.expr_mode(e, Mode::Use)?;
        if !lvalue {
            self.add_temp_value(v, &ty)?;
        }
        let v = self.need(v, &ty);
        let s = v.into_struct_value();
        let ptr = self.builder.build_extract_value(s, 0, "").map_err(llvm_err)?;
        let len = self.builder.build_extract_value(s, 1, "").map_err(llvm_err)?;
        Ok((ptr, len))
    }

    /// An index expression's value, as a `usize`.
    pub(super) fn usize_value(&mut self, e: &'a tir::Expr) -> GenResult<IntValue<'ctx>> {
        let v = self.expr_mode(e, Mode::Use)?;
        Ok(self.need_int(v, &e.ty))
    }

    /// `base[lo..hi]` or `base[lo..=hi]`: a view of bytes of a `str` or `String`, or of elements of a slice or
    /// array. An inclusive end is checked as `hi < len` and then advanced, so `hi + 1` cannot overflow.
    pub(super) fn slice(
        &mut self,
        base: &'a tir::Expr,
        lo: &'a tir::Expr,
        hi: &'a tir::Expr,
        inclusive: bool,
        span: Span,
    ) -> GenResult<StructValue<'ctx>> {
        if let Ty::Array(_, n) = &base.ty {
            let n = *n;
            let base_ptr = self.place_ptr(base)?;
            let base_ptr = base_ptr.unwrap_or_else(|| self.cx.ptr_type(AddressSpace::default()).get_undef());
            let lo_v = self.usize_value(lo)?;
            let hi_v = self.usize_value(hi)?;
            let hi_v = self.slice_end(lo_v, hi_v, self.usize_ty.const_int(n, false), inclusive, span)?;
            self.bounds_guard_ule(lo_v, hi_v, span)?;
            let array_t = self.llvm_ty(&base.ty).expect("an array has a type");
            let zero = self.usize_ty.const_zero();
            // SAFETY (LLVM): lo <= hi <= n.
            let p =
                unsafe { self.builder.build_in_bounds_gep(array_t, base_ptr, &[zero, lo_v], "") }.map_err(llvm_err)?;
            let len = self.builder.build_int_sub(hi_v, lo_v, "").map_err(llvm_err)?;
            return self.make_str(p.into(), len.into());
        }
        let (ptr, len) = self.view_parts(base)?;
        let lo_v = self.usize_value(lo)?;
        let hi_v = self.usize_value(hi)?;
        let hi_v = self.slice_end(lo_v, hi_v, len.into_int_value(), inclusive, span)?;
        self.bounds_guard_ule(lo_v, hi_v, span)?;
        // A `str` or `String` slice keeps the text valid UTF-8, so both of its ends must be character boundaries
        // (`spec/stdlib.md`, "Slicing"). A byte slice of `[u8]` is not checked this way.
        if matches!(base.ty, Ty::Str | Ty::String) {
            self.char_boundary_guard(ptr.into_pointer_value(), len.into_int_value(), lo_v, span)?;
            self.char_boundary_guard(ptr.into_pointer_value(), len.into_int_value(), hi_v, span)?;
        }
        // The element type of a slice or a `List` decides the stride; `str` and `String` are bytes. Slicing a
        // slice of `i32` by three elements must move three elements, not three bytes.
        let elem_ty = match &base.ty {
            Ty::Slice(elem) => self.llvm_ty(elem),
            other => self.list_info(other).and_then(|(elem, _)| self.llvm_ty(&elem)),
        };
        let elem_ty = elem_ty.unwrap_or_else(|| self.cx.i8_type().into());
        // SAFETY (LLVM): lo <= hi <= the base length.
        let p = unsafe { self.builder.build_in_bounds_gep(elem_ty, ptr.into_pointer_value(), &[lo_v], "") }
            .map_err(llvm_err)?;
        let len = self.builder.build_int_sub(hi_v, lo_v, "").map_err(llvm_err)?;
        self.make_str(p.into(), len.into())
    }

    // ----- capacity and editing (`spec/stdlib.md`, "String capacity and editing") -----

    fn text(&mut self, e: &'a tir::Expr) -> GenResult<Option<Text<'ctx>>> {
        let Some(addr) = self.place_ptr(e)? else { return Ok(None) };
        Ok(Some(self.text_at(addr)?))
    }
    fn text_at(&mut self, addr: PointerValue<'ctx>) -> GenResult<Text<'ctx>> {
        let (data, len) = self.parts_at(addr, &Ty::String)?;
        let cap = self
            .builder
            .build_call(self.module.get_function("carrot.sso.cap").expect("text ABI"), &[addr.into()], "")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("capacity")
            .into_int_value();
        Ok(Text { addr, data: data.into_pointer_value(), len: len.into_int_value(), cap })
    }
    fn text_store(&mut self, t: &Text<'ctx>) -> GenResult<()> {
        self.builder
            .build_call(
                self.module.get_function("carrot.sso.setlen").expect("text ABI"),
                &[t.addr.into(), t.len.into(), t.cap.into()],
                "",
            )
            .map_err(llvm_err)?;
        Ok(())
    }
    fn reserve_text(
        &mut self,
        addr: PointerValue<'ctx>,
        need: IntValue<'ctx>,
        fallible: bool,
        span: Span,
    ) -> GenResult<IntValue<'ctx>> {
        let saved = self.current_span;
        self.current_span = Some(span);
        let (site, size) = self.site();
        self.current_span = saved;
        let alloc = if fallible { self.rt.try_alloc } else { self.rt.alloc }.as_global_value().as_pointer_value();
        let realloc = if fallible { self.rt.try_realloc } else { self.rt.realloc }.as_global_value().as_pointer_value();
        Ok(self
            .builder
            .build_call(
                self.module.get_function("carrot.sso.reserve").expect("text ABI"),
                &[addr.into(), need.into(), alloc.into(), realloc.into(), site.into(), size.into()],
                "",
            )
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("status")
            .into_int_value())
    }
    fn text_grow(&mut self, t: &mut Text<'ctx>, need: IntValue<'ctx>, span: Span) -> GenResult<()> {
        let status = self.reserve_text(t.addr, need, false, span)?;
        let ok = self
            .builder
            .build_int_compare(IntPredicate::EQ, status, self.cx.i32_type().const_int(TRY_OK, false), "")
            .map_err(llvm_err)?;
        self.check(ok, "String capacity overflow", span)?;
        *t = self.text_at(t.addr)?;
        Ok(())
    }
    fn text_try_reserve(
        &mut self,
        t: &mut Text<'ctx>,
        additional: IntValue<'ctx>,
        span: Span,
    ) -> GenResult<IntValue<'ctx>> {
        let need = self.builder.build_int_add(t.len, additional, "").map_err(llvm_err)?;
        let wraps = self.builder.build_int_compare(IntPredicate::ULT, need, t.len, "").map_err(llvm_err)?;
        let total = self
            .builder
            .build_select(wraps, self.usize_ty.const_all_ones(), need, "")
            .map_err(llvm_err)?
            .into_int_value();
        self.reserve_text(t.addr, total, true, span)
    }

    /// Panics with `message` unless byte offset `at` is a character boundary of the text at `data` (0, the length,
    /// or a byte that does not continue a character).
    fn check_text_boundary(
        &mut self,
        data: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        at: IntValue<'ctx>,
        message: &str,
        span: Span,
    ) -> GenResult<()> {
        let at_zero =
            self.builder.build_int_compare(IntPredicate::EQ, at, self.usize_ty.const_zero(), "").map_err(llvm_err)?;
        let at_len = self.builder.build_int_compare(IntPredicate::EQ, at, len, "").map_err(llvm_err)?;
        let edge = self.builder.build_or(at_zero, at_len, "").map_err(llvm_err)?;
        let inside = self.new_block("text.boundary");
        let done = self.new_block("text.boundary.end");
        self.builder.build_conditional_branch(edge, done, inside).map_err(llvm_err)?;
        self.builder.position_at_end(inside);
        // SAFETY (LLVM): `at` is inside the buffer (0 < at < len) when this block runs.
        let p = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), data, &[at], "boundary.byte") }
            .map_err(llvm_err)?;
        let byte = self.builder.build_load(self.cx.i8_type(), p, "").map_err(llvm_err)?.into_int_value();
        let masked = self.builder.build_and(byte, self.cx.i8_type().const_int(0xC0, false), "").map_err(llvm_err)?;
        let continuation = self
            .builder
            .build_int_compare(IntPredicate::EQ, masked, self.cx.i8_type().const_int(0x80, false), "")
            .map_err(llvm_err)?;
        let boundary = self.builder.build_not(continuation, "").map_err(llvm_err)?;
        self.check(boundary, message, span)?;
        self.builder.build_unconditional_branch(done).map_err(llvm_err)?;
        self.builder.position_at_end(done);
        Ok(())
    }

    /// The buffer methods of `String`. `None` when `m` is not one of them.
    pub(super) fn string_method(
        &mut self,
        m: Method,
        args: &'a [tir::Expr],
        ty: &Ty,
        span: Span,
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        match m {
            Method::StringCapacity => {
                let Some(t) = self.text(&args[0])? else { return Ok(None) };
                Ok(Some(t.cap.into()))
            }
            Method::StringReserve => {
                let additional = self.expr_mode(&args[1], Mode::Use)?;
                let additional = self.need_int(additional, &Ty::Int(tir::IntTy::Usize));
                let Some(mut t) = self.text(&args[0])? else { return Ok(None) };
                let needed = self.builder.build_int_add(t.len, additional, "").map_err(llvm_err)?;
                let overflow =
                    self.builder.build_int_compare(IntPredicate::ULT, needed, t.len, "").map_err(llvm_err)?;
                let fits = self.builder.build_not(overflow, "").map_err(llvm_err)?;
                self.check(fits, "String reserve: capacity overflow", span)?;
                self.text_grow(&mut t, needed, span)?;
                Ok(None)
            }
            // `try_reserve(additional)`: the fallible `reserve`, which leaves the string unchanged on failure.
            Method::StringTryReserve => {
                let additional = self.expr_mode(&args[1], Mode::Use)?;
                let additional = self.need_int(additional, &Ty::Int(tir::IntTy::Usize));
                let Some(mut t) = self.text(&args[0])? else { return Ok(None) };
                let status = self.text_try_reserve(&mut t, additional, span)?;
                Ok(Some(self.try_result(status, None, ty)?))
            }
            Method::StringShrinkToFit => {
                let Some(t) = self.text(&args[0])? else { return Ok(None) };
                let free = self.rt.free.as_global_value().as_pointer_value();
                let resize = self.rt.realloc.as_global_value().as_pointer_value();
                self.builder
                    .build_call(
                        self.module.get_function("carrot.sso.shrink").expect("text ABI"),
                        &[t.addr.into(), free.into(), resize.into()],
                        "",
                    )
                    .map_err(llvm_err)?;
                Ok(None)
            }
            Method::StringInsertStr => {
                let at = self.expr_mode(&args[1], Mode::Use)?;
                let at = self.need_int(at, &Ty::Int(tir::IntTy::Usize));
                let text = self.expr_mode(&args[2], Mode::Use)?;
                let text = self.need(text, &Ty::Str).into_struct_value();
                let source = self.builder.build_extract_value(text, 0, "").map_err(llvm_err)?.into_pointer_value();
                let count = self.builder.build_extract_value(text, 1, "").map_err(llvm_err)?.into_int_value();
                let Some(mut t) = self.text(&args[0])? else { return Ok(None) };
                let in_bounds = self.builder.build_int_compare(IntPredicate::ULE, at, t.len, "").map_err(llvm_err)?;
                self.check(in_bounds, "insert_str: the index is out of bounds", span)?;
                self.check_text_boundary(t.data, t.len, at, "insert_str: the index is not a character boundary", span)?;
                let needed = self.builder.build_int_add(t.len, count, "").map_err(llvm_err)?;
                let overflow =
                    self.builder.build_int_compare(IntPredicate::ULT, needed, t.len, "").map_err(llvm_err)?;
                let fits = self.builder.build_not(overflow, "").map_err(llvm_err)?;
                self.check(fits, "String capacity overflow", span)?;
                self.text_grow(&mut t, needed, span)?;
                let after = self.builder.build_int_add(at, count, "").map_err(llvm_err)?;
                let tail = self.builder.build_int_sub(t.len, at, "").map_err(llvm_err)?;
                // SAFETY (LLVM): `at <= len`, and the buffer was grown to hold the inserted text.
                let src = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[at], "") }
                    .map_err(llvm_err)?;
                let dst = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[after], "") }
                    .map_err(llvm_err)?;
                self.builder.build_memmove(dst, 1, src, 1, tail).map_err(llvm_err)?;
                let target = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[at], "") }
                    .map_err(llvm_err)?;
                self.builder.build_memcpy(target, 1, source, 1, count).map_err(llvm_err)?;
                t.len = needed;
                self.text_store(&t)?;
                Ok(None)
            }
            Method::StringReplaceRange => {
                let from = self.expr_mode(&args[1], Mode::Use)?;
                let from = self.need_int(from, &Ty::Int(tir::IntTy::Usize));
                let to = self.expr_mode(&args[2], Mode::Use)?;
                let to = self.need_int(to, &Ty::Int(tir::IntTy::Usize));
                let text = self.expr_mode(&args[3], Mode::Use)?;
                let text = self.need(text, &Ty::Str).into_struct_value();
                let source = self.builder.build_extract_value(text, 0, "").map_err(llvm_err)?.into_pointer_value();
                let count = self.builder.build_extract_value(text, 1, "").map_err(llvm_err)?.into_int_value();
                let Some(mut t) = self.text(&args[0])? else { return Ok(None) };
                let ordered = self.builder.build_int_compare(IntPredicate::ULE, from, to, "").map_err(llvm_err)?;
                let in_bounds = self.builder.build_int_compare(IntPredicate::ULE, to, t.len, "").map_err(llvm_err)?;
                let valid = self.builder.build_and(ordered, in_bounds, "").map_err(llvm_err)?;
                self.check(valid, "replace_range: the range is out of bounds", span)?;
                self.check_text_boundary(
                    t.data,
                    t.len,
                    from,
                    "replace_range: the start is not a character boundary",
                    span,
                )?;
                self.check_text_boundary(
                    t.data,
                    t.len,
                    to,
                    "replace_range: the end is not a character boundary",
                    span,
                )?;
                let old = self.builder.build_int_sub(to, from, "").map_err(llvm_err)?;
                // The new length is the text before the range, the replacement, and the text after it.
                let base = self.builder.build_int_sub(t.len, old, "").map_err(llvm_err)?;
                let needed = self.builder.build_int_add(base, count, "").map_err(llvm_err)?;
                let overflow = self.builder.build_int_compare(IntPredicate::ULT, needed, base, "").map_err(llvm_err)?;
                let fits = self.builder.build_not(overflow, "").map_err(llvm_err)?;
                self.check(fits, "String capacity overflow", span)?;
                self.text_grow(&mut t, needed, span)?;
                let after = self.builder.build_int_add(from, count, "").map_err(llvm_err)?;
                let tail = self.builder.build_int_sub(t.len, to, "").map_err(llvm_err)?;
                // SAFETY (LLVM): `to <= len`, and the buffer was grown to hold the replacement text.
                let src = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[to], "") }
                    .map_err(llvm_err)?;
                let dst = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[after], "") }
                    .map_err(llvm_err)?;
                self.builder.build_memmove(dst, 1, src, 1, tail).map_err(llvm_err)?;
                let target = unsafe { self.builder.build_in_bounds_gep(self.cx.i8_type(), t.data, &[from], "") }
                    .map_err(llvm_err)?;
                self.builder.build_memcpy(target, 1, source, 1, count).map_err(llvm_err)?;
                t.len = needed;
                self.text_store(&t)?;
                Ok(None)
            }
            _ => Ok(None),
        }
    }

    /// Panics unless `at` is a character boundary of the `len` bytes at `data`: the start, the end, or a byte that
    /// does not continue a character. The byte is read only when `at < len`, so an empty text is never read.
    fn char_boundary_guard(
        &mut self,
        data: PointerValue<'ctx>,
        len: IntValue<'ctx>,
        at: IntValue<'ctx>,
        span: Span,
    ) -> GenResult<()> {
        let i8_ty = self.cx.i8_type();
        let ok = self.alloca(self.cx.bool_type().into(), "boundary.ok")?;
        self.builder.build_store(ok, self.cx.bool_type().const_int(1, false)).map_err(llvm_err)?;
        let inside = self.new_block("boundary.inside");
        let done = self.new_block("boundary.done");
        let in_text = self.builder.build_int_compare(IntPredicate::ULT, at, len, "").map_err(llvm_err)?;
        self.builder.build_conditional_branch(in_text, inside, done).map_err(llvm_err)?;
        self.builder.position_at_end(inside);
        // SAFETY (LLVM): `at < len`, checked above.
        let p = unsafe { self.builder.build_in_bounds_gep(i8_ty, data, &[at], "") }.map_err(llvm_err)?;
        let byte = self.builder.build_load(i8_ty, p, "").map_err(llvm_err)?.into_int_value();
        let continuation = self.builder.build_and(byte, i8_ty.const_int(0xC0, false), "").map_err(llvm_err)?;
        let is_continuation = self
            .builder
            .build_int_compare(IntPredicate::EQ, continuation, i8_ty.const_int(0x80, false), "")
            .map_err(llvm_err)?;
        let starts_char = self.builder.build_not(is_continuation, "").map_err(llvm_err)?;
        self.builder.build_store(ok, starts_char).map_err(llvm_err)?;
        self.builder.build_unconditional_branch(done).map_err(llvm_err)?;
        self.builder.position_at_end(done);
        let ok = self.builder.build_load(self.cx.bool_type(), ok, "").map_err(llvm_err)?.into_int_value();
        self.check(ok, "slice: the index is not a character boundary", span)
    }

    /// The exclusive end of a slice from its written end: `hi` itself, or `hi + 1` when the range is inclusive.
    /// An inclusive end must be strictly less than `len` and at least `lo`; checking both keeps `hi + 1` from
    /// wrapping and rejects a reversed inclusive range such as `2..=1`, which would otherwise look empty.
    fn slice_end(
        &mut self,
        lo: IntValue<'ctx>,
        hi: IntValue<'ctx>,
        len: IntValue<'ctx>,
        inclusive: bool,
        span: Span,
    ) -> GenResult<IntValue<'ctx>> {
        if !inclusive {
            self.bounds_guard_ule(hi, len, span)?;
            return Ok(hi);
        }
        self.bounds_check(hi, len, span)?;
        self.bounds_guard_ule(lo, hi, span)?;
        self.builder.build_int_add(hi, self.usize_ty.const_int(1, false), "").map_err(llvm_err)
    }
}
