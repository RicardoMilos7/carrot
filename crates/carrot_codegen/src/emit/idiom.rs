//! Loop idioms proven from a checked body, prior to LLVM optimization. Do not
//! change trap order, drop order, debugger stepping or scheduler polls.

use super::{Codegen, GenResult, llvm_err};
use carrot_tir::{self as tir, ExprKind as K, IntTy, Ty};

impl<'ctx> Codegen<'ctx, '_> {
    /// Recognize exactly a constant byte fill of a known-in-bounds range of a
    /// fixed array. The range expressions have already been evaluated. Do not
    /// speculate loads or skip an effectful body, including a zero-trip loop.
    pub(super) fn byte_fill_loop(
        &self,
        var: Option<tir::LocalId>,
        lo: &tir::Expr,
        hi: &tir::Expr,
        inclusive: bool,
        body: &tir::Block,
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
        let assignment = match (body.stmts.as_slice(), body.tail.as_deref()) {
            ([tir::Stmt::Expr(statement)], None) | ([], Some(statement)) => statement,
            _ => return Ok(false),
        };
        let K::Assign(place, value) = &assignment.kind else { return Ok(false) };
        let K::Index(base, index) = &place.kind else { return Ok(false) };
        let (K::Local(array), Ty::Array(elem, len), K::Int(byte)) = (&base.kind, &base.ty, &value.kind) else {
            return Ok(false);
        };
        if **elem != Ty::Int(IntTy::U8)
            || value.ty != **elem
            || hi > *len
            || u8::try_from(*byte).is_err()
            || index.ty != Ty::Int(IntTy::Usize)
            || i128::from(hi) > IntTy::Usize.max()
        {
            return Ok(false);
        }
        // A direct cast of the induction variable is exact throughout [lo, hi).
        // Reject offsets, coercion chains, and calls, even if they look equivalent.
        let index = match &index.kind {
            K::Cast(inner) => &inner.kind,
            other => other,
        };
        if !matches!(index, K::Local(i) if *i == var) {
            return Ok(false);
        }
        if count == 0 {
            return Ok(true);
        }
        let Some(mut ptr) = self.slots[array.0] else { return Ok(false) };
        if lo != 0 {
            // SAFETY (LLVM): count > 0 and lo + count <= the allocation's fixed byte length.
            ptr = unsafe {
                self.builder.build_in_bounds_gep(
                    self.cx.i8_type(),
                    ptr,
                    &[self.usize_ty.const_int(lo, false)],
                    "fill.start",
                )
            }
            .map_err(llvm_err)?;
        }
        self.builder
            .build_memset(
                ptr,
                1,
                self.cx.i8_type().const_int(*byte as u64, false),
                self.usize_ty.const_int(count, false),
            )
            .map_err(llvm_err)?;
        Ok(true)
    }
}
