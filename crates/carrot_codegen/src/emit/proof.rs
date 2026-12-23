//! Numeric facts about a *value*, not a mutable place. This intentionally does
//! not propagate facts across statements, calls, references, or loop backedges.
//! If a conversion, intermediate result, or the analysis itself cannot fit, use
//! the original checked path. This also keeps evaluation order and panic spans.

use carrot_tir::{BinOp, Expr, ExprKind, IntTy, Ty};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Range {
    lo: i128,
    hi: i128,
}

impl Range {
    fn full(ty: IntTy) -> Option<Self> {
        (ty != IntTy::U128).then(|| Self { lo: ty.min(), hi: ty.max() })
    }

    fn fits(self, ty: IntTy) -> bool {
        ty != IntTy::U128 && self.lo >= ty.min() && self.hi <= ty.max()
    }

    /// The mathematical result, not a result in the target bit width. `None`
    /// if even the analysis's i128 arithmetic cannot represent the endpoints.
    fn apply(self, op: BinOp, b: Self) -> Option<Self> {
        let (lo, hi) = match op {
            BinOp::Add => (self.lo.checked_add(b.lo)?, self.hi.checked_add(b.hi)?),
            BinOp::Sub => (self.lo.checked_sub(b.hi)?, self.hi.checked_sub(b.lo)?),
            BinOp::Mul => {
                let products = [
                    self.lo.checked_mul(b.lo)?,
                    self.lo.checked_mul(b.hi)?,
                    self.hi.checked_mul(b.lo)?,
                    self.hi.checked_mul(b.hi)?,
                ];
                (*products.iter().min()?, *products.iter().max()?)
            }
            _ => return None,
        };
        Some(Self { lo, hi })
    }

    pub(super) fn excludes(self, n: i128) -> bool {
        n < self.lo || n > self.hi
    }

    pub(super) fn below(self, exclusive_end: i128) -> bool {
        self.lo >= 0 && self.hi < exclusive_end
    }
}

/// Bound compiler work even on hostile deeply nested expressions. The fallback
/// is always the type's full range, never a partial/incomplete proof.
pub(super) fn value(e: &Expr) -> Option<Range> {
    bounded(e, &mut 24)
}

fn bounded(e: &Expr, fuel: &mut usize) -> Option<Range> {
    let Ty::Int(ty) = e.ty else { return None };
    let full = Range::full(ty)?;
    if *fuel == 0 {
        return Some(full);
    }
    *fuel -= 1;
    let inferred = match &e.kind {
        ExprKind::Int(n) => Some(Range { lo: *n, hi: *n }),
        // A cast which could truncate, wrap, or change sign is not a widening proof.
        ExprKind::Cast(inner) => bounded(inner, fuel),
        ExprKind::Binary(BinOp::BitAnd, a, b) => [a, b].iter().find_map(|x| {
            if let ExprKind::Int(mask) = x.kind
                && mask >= 0
            {
                Some(Range { lo: 0, hi: mask })
            } else {
                None
            }
        }),
        ExprKind::Binary(op @ (BinOp::Add | BinOp::Sub | BinOp::Mul), a, b) => {
            bounded(a, fuel).zip(bounded(b, fuel)).and_then(|(a, b)| a.apply(*op, b))
        }
        _ => None,
    };
    Some(inferred.filter(|r| r.fits(ty)).unwrap_or(full))
}

pub(super) fn no_wrap(ty: IntTy, op: BinOp, a: &Expr, b: &Expr) -> bool {
    value(a).zip(value(b)).and_then(|(a, b)| a.apply(op, b)).is_some_and(|r| r.fits(ty))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_diag::{FileId, Span};
    use carrot_tir::LocalId;

    fn expr(ty: IntTy, kind: ExprKind) -> Expr {
        Expr { kind, ty: Ty::Int(ty), span: Span::new(FileId(0), 0, 0) }
    }
    fn local(ty: IntTy) -> Expr {
        expr(ty, ExprKind::Local(LocalId(0)))
    }

    #[test]
    fn widenings_masks_and_intermediate_wraps() {
        let wide = expr(IntTy::I32, ExprKind::Cast(Box::new(local(IntTy::I8))));
        assert!(no_wrap(IntTy::I32, BinOp::Mul, &wide, &wide));
        let byte = local(IntTy::U8);
        let one = expr(IntTy::U8, ExprKind::Int(1));
        assert!(!no_wrap(IntTy::U8, BinOp::Add, &byte, &one));
        let sum = expr(IntTy::U8, ExprKind::Binary(BinOp::Add, Box::new(byte), Box::new(one)));
        assert_eq!(value(&sum), Range::full(IntTy::U8)); // release wraps 255 + 1
        let signed = expr(IntTy::I8, ExprKind::Cast(Box::new(sum)));
        assert_eq!(value(&signed), Range::full(IntTy::I8)); // 255 can become -1
        let masked = expr(
            IntTy::I8,
            ExprKind::Binary(BinOp::BitAnd, Box::new(signed), Box::new(expr(IntTy::I8, ExprKind::Int(7)))),
        );
        assert!(value(&masked).unwrap().below(8));
        assert!(!value(&masked).unwrap().below(7));
        assert!(!value(&masked).unwrap().below(0));
        assert!(value(&local(IntTy::U128)).is_none());
        let a = local(IntTy::I128);
        assert!(!no_wrap(IntTy::I128, BinOp::Mul, &a, &a));
    }

    #[test]
    fn interval_operations_enclose_the_exhaustive_small_integer_oracle() {
        let intervals = (-4..=4).flat_map(|lo| (lo..=4).map(move |hi| Range { lo, hi })).collect::<Vec<_>>();
        for &a in &intervals {
            for &b in &intervals {
                for op in [BinOp::Add, BinOp::Sub, BinOp::Mul] {
                    let r = a.apply(op, b).unwrap();
                    for x in a.lo..=a.hi {
                        for y in b.lo..=b.hi {
                            let n = match op {
                                BinOp::Add => x + y,
                                BinOp::Sub => x - y,
                                _ => x * y,
                            };
                            assert!(!r.excludes(n));
                        }
                    }
                }
            }
        }
    }
}
