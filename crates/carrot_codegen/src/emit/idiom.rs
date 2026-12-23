//! Loop idioms proven from a checked body, prior to LLVM optimization. Do not
//! change trap order, drop order, debugger stepping or scheduler polls.

use super::{Codegen, GenResult, llvm_err};
use carrot_tir::{self as tir, ExprKind as K, IntTy, Ty};
use inkwell::values::{BasicValue, InstructionOpcode, PointerValue};

fn same_index(e: &tir::Expr, var: tir::LocalId) -> bool {
    if e.ty != Ty::Int(IntTy::Usize) {
        return false;
    }
    let kind = match &e.kind {
        K::Cast(inner) => &inner.kind,
        other => other,
    };
    matches!(kind, K::Local(i) if *i == var)
}

/// The pointer must be the allocation itself, not a loaded pointer, parameter, borrowed
/// projection, or phi. Distinct LLVM stack allocations cannot overlap during their lifetimes.
fn is_stack_array(p: PointerValue<'_>) -> bool {
    p.as_instruction_value().is_some_and(|v| v.get_opcode() == InstructionOpcode::Alloca)
}

fn only_expr(b: &tir::Block) -> Option<&tir::Expr> {
    match (b.stmts.as_slice(), b.tail.as_deref()) {
        ([tir::Stmt::Expr(e)], None) | ([], Some(e)) => Some(e),
        _ => None,
    }
}

/// A direct fixed array supplies an initialized, readable byte span. A pointer
/// dereference, temporary, slice or effectful index must still use its original loop.
fn readable_bytes(expr: &tir::Expr, var: tir::LocalId, end: u64) -> Option<tir::LocalId> {
    let K::Index(base, index) = &expr.kind else { return None };
    let (K::Local(local), Ty::Array(elem, len)) = (&base.kind, &base.ty) else { return None };
    (expr.ty == Ty::Int(IntTy::U8) && **elem == expr.ty && end <= *len && same_index(index, var)).then_some(*local)
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    /// Recognize exactly an early return on unequal bytes in a nonempty exclusive,
    /// statically in-bounds range. The unchanged mismatch block performs all usual
    /// return cleanup. No evaluated expressions, drop, user comparison or poll is lost.
    fn byte_compare_loop(
        &mut self,
        var: tir::LocalId,
        lo: u64,
        hi: u64,
        n: u64,
        body: &'a tir::Block,
    ) -> GenResult<bool> {
        if n < 16 || i128::from(hi) > IntTy::Isize.max() {
            return Ok(false);
        }
        let Some(test) = only_expr(body) else { return Ok(false) };
        let K::If(condition, different, None) = &test.kind else { return Ok(false) };
        let K::Binary(tir::BinOp::Ne, left, right) = &condition.kind else { return Ok(false) };
        let Some(exit) = only_expr(different) else { return Ok(false) };
        if !matches!(&exit.kind, K::Return(Some(v)) if matches!(v.kind, K::Bool(false))) {
            return Ok(false);
        }
        let (Some(a), Some(b)) = (readable_bytes(left, var, hi), readable_bytes(right, var, hi)) else {
            return Ok(false);
        };
        let (Some(a), Some(b)) = (self.slots[a.0], self.slots[b.0]) else { return Ok(false) };
        // Reuse the exact target C ABI declaration used by the existing string runtime,
        // never introduce a new target dependency. In a module without it, retain the loop.
        let Some(memcmp) = self.module.get_function("memcmp") else { return Ok(false) };
        let ptr = self.cx.ptr_type(inkwell::AddressSpace::default());
        let sig = self.cx.i32_type().fn_type(&[ptr.into(), ptr.into(), self.usize_ty.into()], false);
        if memcmp.get_type() != sig || memcmp.get_call_conventions() != 0 {
            return Ok(false);
        }
        let at = |ptr, offset| {
            // SAFETY (LLVM): n >= 16 and lo + n <= array length on both sides.
            unsafe {
                self.builder.build_in_bounds_gep(
                    self.cx.i8_type(),
                    ptr,
                    &[self.usize_ty.const_int(offset, false)],
                    "cmp.start",
                )
            }
            .map_err(llvm_err)
        };
        let same = self.new_block("cmp.same");
        let mismatch = self.new_block("cmp.different");
        // Do not pay a libc call to reject a different first or second byte. Keep these
        // scalar so a just-written byte never needs a partially forwarded wide load.
        for offset in [lo, lo + 1] {
            let next = self.new_block("cmp.rest");
            let byte = |ptr| {
                self.builder
                    .build_load(self.cx.i8_type(), at(ptr, offset)?, "cmp.byte")
                    .map(|v| v.into_int_value())
                    .map_err(llvm_err)
            };
            let equal = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, byte(a)?, byte(b)?, "cmp.prefix.equal")
                .map_err(llvm_err)?;
            self.builder.build_conditional_branch(equal, next, mismatch).map_err(llvm_err)?;
            self.builder.position_at_end(next);
        }
        let size = self.usize_ty.const_int(n - 2, false);
        // Every remaining byte is valid. Identical and overlapping read-only spans are legal.
        let order = self
            .builder
            .build_call(memcmp, &[at(a, lo + 2)?.into(), at(b, lo + 2)?.into(), size.into()], "byte.order")
            .map_err(llvm_err)?
            .try_as_basic_value()
            .basic()
            .expect("memcmp returns int")
            .into_int_value();
        let eq = self
            .builder
            .build_int_compare(inkwell::IntPredicate::EQ, order, self.cx.i32_type().const_zero(), "byte.equal")
            .map_err(llvm_err)?;
        self.builder.build_conditional_branch(eq, same, mismatch).map_err(llvm_err)?;
        self.builder.position_at_end(mismatch);
        self.block(different, super::Mode::Use)?;
        // Return already branched to the original cleanup; complete its dead continuation.
        self.builder.build_unconditional_branch(same).map_err(llvm_err)?;
        self.builder.position_at_end(same);
        Ok(true)
    }

    /// Recognize a byte comparison, copy, or constant fill of a known-in-bounds range of a
    /// fixed array. The range expressions have already been evaluated. Do not
    /// speculate loads or skip an effectful body, including a zero-trip loop.
    pub(super) fn byte_loop(
        &mut self,
        var: Option<tir::LocalId>,
        lo: &tir::Expr,
        hi: &tir::Expr,
        inclusive: bool,
        body: &'a tir::Block,
        polls: bool,
    ) -> GenResult<bool> {
        // The release LLVM pipeline already recognizes this case. Restrict explicit
        // replacement to O0, where it measurably helps, with no change to release loops.
        if self.optimized || self.debug.is_some() || self.sanitized || inclusive {
            return Ok(false);
        }
        let (Some(var), K::Int(lo), K::Int(hi)) = (var, &lo.kind, &hi.kind) else { return Ok(false) };
        let (Ok(lo), Ok(hi)) = (u64::try_from(*lo), u64::try_from(*hi)) else { return Ok(false) };
        let Some(count) = hi.checked_sub(lo) else { return Ok(false) };
        // A body which would actually poll the scheduler must remain a loop.
        if polls && count >= super::control::POLL_BUDGET {
            return Ok(false);
        }
        if self.byte_compare_loop(var, lo, hi, count, body)? {
            return Ok(true);
        }
        let Some(assignment) = only_expr(body) else { return Ok(false) };
        let K::Assign(place, value) = &assignment.kind else { return Ok(false) };
        let K::Index(base, index) = &place.kind else { return Ok(false) };
        let (K::Local(array), Ty::Array(elem, len)) = (&base.kind, &base.ty) else { return Ok(false) };
        if **elem != Ty::Int(IntTy::U8)
            || value.ty != **elem
            || hi > *len
            || i128::from(hi) > IntTy::Usize.max()
            || !same_index(index, var)
        {
            return Ok(false);
        }
        let Some(dest) = self.slots[array.0] else { return Ok(false) };
        enum Op<'c> {
            Fill(u8),
            Copy(PointerValue<'c>),
        }
        let op = match &value.kind {
            K::Int(n) => match u8::try_from(*n) {
                Ok(b) => Op::Fill(b),
                Err(_) => return Ok(false),
            },
            K::Index(src, ix) => {
                let (K::Local(local), Ty::Array(elem, src_len)) = (&src.kind, &src.ty) else { return Ok(false) };
                if **elem != Ty::Int(IntTy::U8) || hi > *src_len || !same_index(ix, var) {
                    return Ok(false);
                }
                let Some(source) = self.slots[local.0] else { return Ok(false) };
                if source == dest || !is_stack_array(source) || !is_stack_array(dest) {
                    return Ok(false);
                }
                Op::Copy(source)
            }
            _ => return Ok(false),
        };
        if count == 0 {
            return Ok(true);
        }
        let at_start = |p, name| {
            if lo == 0 {
                return Ok(p);
            }
            // SAFETY (LLVM): count > 0 and lo + count <= the allocation's fixed byte length.
            unsafe {
                self.builder.build_in_bounds_gep(self.cx.i8_type(), p, &[self.usize_ty.const_int(lo, false)], name)
            }
            .map_err(llvm_err)
        };
        let dest = at_start(dest, "byte.dest")?;
        let size = self.usize_ty.const_int(count, false);
        match op {
            Op::Fill(byte) => {
                self.builder.build_memset(dest, 1, self.cx.i8_type().const_int(u64::from(byte), false), size)
            }
            Op::Copy(source) => self.builder.build_memcpy(dest, 1, at_start(source, "byte.source")?, 1, size),
        }
        .map_err(llvm_err)?;
        Ok(true)
    }
}
