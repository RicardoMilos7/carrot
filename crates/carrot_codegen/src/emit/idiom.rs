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
fn is_stack_slot(p: PointerValue<'_>) -> bool {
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

/// A pure induction expression with constant stride. Check the first and last *executed*
/// iteration in every intermediate integer type; monotonicity then proves that ordinary
/// checked arithmetic and casts cannot trap or wrap on any intermediate iteration.
fn affine(e: &tir::Expr, var: tir::LocalId, lo: u64, hi: u64, fuel: &mut usize) -> Option<(i128, i128)> {
    use tir::BinOp as B;
    *fuel = fuel.checked_sub(1)?;
    let Ty::Int(ty) = e.ty else { return None };
    if lo >= hi || ty == IntTy::U128 {
        return None;
    }
    let (a, step) = match &e.kind {
        K::Local(i) if *i == var => (i128::from(lo), 1),
        K::Int(n) => (*n, 0),
        K::Cast(x) => affine(x, var, lo, hi, fuel)?,
        K::Binary(op @ (B::Add | B::Sub | B::Mul), x, y) => {
            let (a, m) = affine(x, var, lo, hi, fuel)?;
            let (b, n) = affine(y, var, lo, hi, fuel)?;
            match op {
                B::Add => (a.checked_add(b)?, m.checked_add(n)?),
                B::Sub => (a.checked_sub(b)?, m.checked_sub(n)?),
                B::Mul if n == 0 => (a.checked_mul(b)?, m.checked_mul(b)?),
                B::Mul if m == 0 => (a.checked_mul(b)?, n.checked_mul(a)?),
                _ => return None,
            }
        }
        _ => return None,
    };
    let last = a.checked_add(step.checked_mul(i128::from(hi - lo - 1))?)?;
    (step >= 0 && a >= ty.min() && last <= ty.max()).then_some((a, step))
}

#[derive(Clone, Copy)]
struct ByteSpan {
    id: tir::LocalId,
    start: u64,
    /// An actual immutable function-parameter reference binding, not a local ref/view or projection.
    param_ref: bool,
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    /// An exact stride-one span within one initialized array, not a raw-pointer access.
    fn byte_span(&self, e: &tir::Expr, var: tir::LocalId, lo: u64, hi: u64) -> Option<ByteSpan> {
        let K::Index(base, ix) = &e.kind else { return None };
        let Ty::Array(elem, len) = &base.ty else { return None };
        if e.ty != Ty::Int(IntTy::U8) || **elem != e.ty || ix.ty != Ty::Int(IntTy::Usize) {
            return None;
        }
        let (id, param_ref) = match &base.kind {
            K::Local(id) => (*id, false),
            K::DerefRef(reference)
                if let K::Local(id) = reference.kind
                    && self.locals[id.0].ref_param
                    && !self.locals[id.0].mutable =>
            {
                (id, true)
            }
            _ => return None,
        };
        let (start, 1) = affine(ix, var, lo, hi, &mut 12)? else { return None };
        let start = u64::try_from(start).ok()?;
        let end = start.checked_add(hi - lo)?;
        (end <= *len && i128::from(end) <= IntTy::Isize.max()).then_some(ByteSpan { id, start, param_ref })
    }

    fn span_pointer(&self, span: ByteSpan) -> GenResult<PointerValue<'ctx>> {
        let mut ptr = self.slots[span.id.0].expect("fixed byte array or reference has storage");
        if span.param_ref {
            ptr = self
                .builder
                .build_load(self.cx.ptr_type(inkwell::AddressSpace::default()), ptr, "byte.array")
                .map_err(llvm_err)?
                .into_pointer_value();
        }
        // SAFETY (LLVM): byte_span proves every byte including the last is inside this array.
        unsafe {
            self.builder.build_in_bounds_gep(
                self.cx.i8_type(),
                ptr,
                &[self.usize_ty.const_int(span.start, false)],
                "byte.span",
            )
        }
        .map_err(llvm_err)
    }

    /// Prove disjoint storage: two different allocations or an allocation and an
    /// incoming argument. A locally formed view/capture is not proof.
    fn independent_word(&self, bytes: ByteSpan, scalar: tir::LocalId) -> bool {
        let (Some(a), Some(w)) = (self.slots[bytes.id.0], self.slots[scalar.0]) else { return false };
        let incoming = |p: PointerValue<'ctx>| self.current_fn().get_param_iter().any(|arg| arg == p);
        a != w
            && ((is_stack_slot(w) && (bytes.param_ref || is_stack_slot(a) || incoming(a)))
                || (!bytes.param_ref && is_stack_slot(a) && incoming(w)))
    }

    /// Replace the *counted* little-endian accumulation/scatter loop, not an already
    /// unrolled straight-line expression. The latter can regress when reading a recently
    /// updated byte. Exactly one input/output byte and one shift per lane; no other effects.
    fn word_loop(&self, var: tir::LocalId, lo: u64, hi: u64, body: &tir::Block) -> GenResult<bool> {
        use tir::BinOp as B;
        if self.target_data.get_byte_ordering() != inkwell::targets::ByteOrdering::LittleEndian {
            return Ok(false);
        }
        let Some(stmt) = only_expr(body) else { return Ok(false) };
        let (write, word, bytes, shift) = match &stmt.kind {
            K::CompoundAssign(B::BitOr, word, rhs) | K::Assign(word, rhs) if matches!(word.kind, K::Local(_)) => {
                let rhs = if matches!(stmt.kind, K::Assign(..)) {
                    let K::Binary(B::BitOr, old, rhs) = &rhs.kind else { return Ok(false) };
                    if !matches!((&word.kind,&old.kind),(K::Local(a),K::Local(b)) if a == b) {
                        return Ok(false);
                    }
                    rhs
                } else {
                    rhs
                };
                let K::Binary(B::Shl, byte, shift) = &rhs.kind else { return Ok(false) };
                if rhs.ty != word.ty || byte.ty != word.ty {
                    return Ok(false);
                }
                let K::Cast(byte) = &byte.kind else { return Ok(false) };
                (false, word, byte, shift)
            }
            K::Assign(bytes, rhs) if rhs.ty == Ty::Int(IntTy::U8) => {
                let K::Cast(shifted) = &rhs.kind else { return Ok(false) };
                let K::Binary(B::Shr, word, shift) = &shifted.kind else { return Ok(false) };
                if shifted.ty != word.ty {
                    return Ok(false);
                }
                (true, word, bytes, shift)
            }
            _ => return Ok(false),
        };
        let (K::Local(word_id), Ty::Int(ty @ (IntTy::U16 | IntTy::U32 | IntTy::U64))) = (&word.kind, &word.ty) else {
            return Ok(false);
        };
        if hi - lo != u64::from(ty.bits() / 8) || affine(shift, var, lo, hi, &mut 12) != Some((0, 8)) {
            return Ok(false);
        }
        let Some(span) = self.byte_span(bytes, var, lo, hi) else { return Ok(false) };
        if !self.independent_word(span, *word_id) {
            return Ok(false);
        }
        let word_slot = self.slots[word_id.0].expect("scalar slot");
        let p = self.span_pointer(span)?;
        let ty = self.int_ty(*ty);
        let word = self.builder.build_load(ty, word_slot, "le.acc").map_err(llvm_err)?.into_int_value();
        if write {
            self.builder.build_store(p, word).map_err(llvm_err)?.set_alignment(1).map_err(|e| e.to_string())?;
        } else {
            let value = self.builder.build_load(ty, p, "le.word").map_err(llvm_err)?.into_int_value();
            value.as_instruction_value().expect("LLVM load").set_alignment(1).map_err(|e| e.to_string())?;
            let result = self.builder.build_or(word, value, "le.accumulated").map_err(llvm_err)?;
            self.builder.build_store(word_slot, result).map_err(llvm_err)?;
        }
        Ok(true)
    }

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
        if (matches!(count, 2 | 4 | 8) && self.word_loop(var, lo, hi, body)?)
            || self.byte_compare_loop(var, lo, hi, count, body)?
        {
            return Ok(true);
        }
        // A literal empty range never evaluates the body, even if an index there would trap.
        if count == 0 {
            return Ok(true);
        }
        let Some(assignment) = only_expr(body) else { return Ok(false) };
        let K::Assign(place, value) = &assignment.kind else { return Ok(false) };
        let Some(dst) = self.byte_span(place, var, lo, hi) else { return Ok(false) };
        let size = self.usize_ty.const_int(count, false);
        if let K::Int(byte) = value.kind {
            let Ok(byte) = u8::try_from(byte) else { return Ok(false) };
            self.builder
                .build_memset(self.span_pointer(dst)?, 1, self.cx.i8_type().const_int(u64::from(byte), false), size)
                .map_err(llvm_err)?;
            return Ok(true);
        }
        let Some(src) = self.byte_span(value, var, lo, hi) else { return Ok(false) };
        let (Some(a), Some(b)) = (self.slots[dst.id.0], self.slots[src.id.0]) else { return Ok(false) };
        let overlaps = if dst.param_ref == src.param_ref && a == b {
            // Ordered byte assignment shifts left like memmove. A rightward overlapping
            // shift instead propagates the earlier stored bytes: memmove would be wrong.
            if dst.start == src.start {
                return Ok(true);
            }
            if src.start < dst.start && dst.start - src.start < count {
                return Ok(false);
            }
            dst.start < src.start && src.start - dst.start < count
        } else {
            // Distinct *locals* aren't enough: two parameters/views could alias. Require at
            // least one non-forwarded stack allocation and prove the other is independent.
            let owned = |s: ByteSpan, p| !s.param_ref && is_stack_slot(p);
            let input = |s: ByteSpan, p: PointerValue<'ctx>| {
                s.param_ref || self.current_fn().get_param_iter().any(|arg| arg == p)
            };
            if a == b || !(owned(dst, a) && (owned(src, b) || input(src, b)) || owned(src, b) && input(dst, a)) {
                return Ok(false);
            }
            false
        };
        let (dst, src) = (self.span_pointer(dst)?, self.span_pointer(src)?);
        if overlaps {
            self.builder.build_memmove(dst, 1, src, 1, size)
        } else {
            self.builder.build_memcpy(dst, 1, src, 1, size)
        }
        .map_err(llvm_err)?;
        Ok(true)
    }
}
