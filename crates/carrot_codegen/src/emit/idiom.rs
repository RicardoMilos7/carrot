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

impl<'ctx> Codegen<'ctx, '_> {
    /// Recognize exactly a byte copy or constant fill of a known-in-bounds range of a
    /// fixed array. The range expressions have already been evaluated. Do not
    /// speculate loads or skip an effectful body, including a zero-trip loop.
    pub(super) fn byte_loop(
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
