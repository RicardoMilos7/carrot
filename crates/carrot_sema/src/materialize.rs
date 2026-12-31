//! The type rule `const` values follow (`spec/const-eval.md`, CE3): which types can cross from compile-time
//! evaluation into the program.

use crate::globals::Globals;
use carrot_tir::{Expr, ExprKind, Ty};

impl Globals {
    /// Whether a value of `ty` can be materialized as literals in the program (CE3): scalars, `str`, `String`,
    /// and tuples, arrays, structs, enums, `Option`, `Result`, and ranges built from them. `Never` and `Error`
    /// are accepted so that a diverging or already-reported expression adds no second error.
    pub(crate) fn materializable(&self, ty: &Ty) -> bool {
        self.materializable_in(ty, &mut Vec::new())
    }

    /// AG2 admits a directly constructed payload-free enum default even when other
    /// variants carry non-materializable types (#2297). A signature pass cannot
    /// resolve the expression yet, so defer just this candidate to its typed body.
    pub(crate) fn default_materializable_candidate(&self, ty: &Ty) -> bool {
        self.materializable(ty)
            || matches!(ty, Ty::Enum(a) if self.enums[a.id].variants.iter().any(|v| v.fields.is_empty()))
    }

    /// The special default must actually construct a valid empty variant. Do not
    /// infer eligibility from the enum type alone or from an arbitrary CTFE call.
    pub(crate) fn default_materializable(&self, ty: &Ty, value: &Expr) -> bool {
        self.materializable(ty)
            || value.ty == Ty::Error
            || matches!((ty, &value.kind),
                (Ty::Enum(a), ExprKind::Variant(index, fields))
                    if fields.is_empty()
                        && self.enums[a.id].variants.get(*index).is_some_and(|v| v.fields.is_empty()))
    }

    fn materializable_in(&self, ty: &Ty, seen: &mut Vec<(bool, usize)>) -> bool {
        match ty {
            Ty::Unit
            | Ty::Bool
            | Ty::Char
            | Ty::Int(_)
            | Ty::Float(_)
            | Ty::Str
            | Ty::String
            | Ty::Never
            | Ty::Error => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.materializable_in(t, seen)),
            Ty::Array(t, _) => self.materializable_in(t, seen),
            Ty::Struct(a) | Ty::Enum(a) => {
                // Lists/maps are runtime allocations even if an instance is registered before its fields
                // have been populated. Their empty values are not compile-time literals either.
                if self.list_parts(ty).is_some() || self.map_parts(ty).is_some() {
                    return false;
                }
                let key = (matches!(ty, Ty::Enum(_)), a.id);
                // A type that reaches itself does so through a `Heap` or a `List`, which is rejected there.
                if seen.contains(&key) {
                    return true;
                }
                seen.push(key);
                let ok = if key.0 {
                    self.enums[a.id]
                        .variants
                        .iter()
                        .all(|v| v.fields.iter().all(|f| self.materializable_in(&f.ty, seen)))
                } else {
                    self.structs[a.id].fields.iter().all(|f| self.materializable_in(&f.ty, seen))
                };
                seen.pop();
                ok
            }
            Ty::Fn { .. }
            | Ty::Ref { .. }
            | Ty::Slice(_)
            | Ty::Heap(_, _)
            | Ty::Any(_)
            | Ty::CPtr(_)
            | Ty::Param(_)
            | Ty::Const(_)
            | Ty::ConstStr(_)
            | Ty::Projection { .. }
            | Ty::TryFromError { .. }
            | Ty::FieldOf { .. } => false,
        }
    }
}

impl Globals {
    /// Whether an immutable `static` may have the type `ty` because of the atomics in it (`spec/globals.md`, GL2): an
    /// atomic scalar, or a tuple, array, or struct without a `Drop` implementation of such types and plain,
    /// materializable ones.
    pub(crate) fn holds_static_atomics(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Tuple(ts) => ts.iter().all(|t| self.holds_static_atomics(t)),
            Ty::Array(t, _) => self.holds_static_atomics(t),
            Ty::Struct(a) if self.structs[a.id].is_atomic_scalar() => true,
            // A type cannot hold itself without a `Heap` or a `List`, which are not allowed here.
            Ty::Struct(a) if self.structs[a.id].drop_method.is_none() && !self.plain(ty) => {
                self.structs[a.id].fields.iter().all(|f| self.holds_static_atomics(&f.ty))
            }
            _ => self.plain(ty) && self.materializable(ty),
        }
    }

    /// Whether a value of `ty` is plain data (`spec/globals.md`, GL2): it owns no memory and has no destructor, so a
    /// static of this type is never dropped. A `String`, a collection, a handle, and a closure are not plain.
    pub(crate) fn plain(&self, ty: &Ty) -> bool {
        self.plain_in(ty, &mut Vec::new())
    }

    fn plain_in(&self, ty: &Ty, seen: &mut Vec<(bool, usize)>) -> bool {
        match ty {
            Ty::Unit | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) | Ty::Str | Ty::Never | Ty::Error => true,
            Ty::Tuple(ts) => ts.iter().all(|t| self.plain_in(t, seen)),
            Ty::Array(t, _) => self.plain_in(t, seen),
            Ty::Struct(a) | Ty::Enum(a) => {
                let is_enum = matches!(ty, Ty::Enum(_));
                let key = (is_enum, a.id);
                // A recursive type reaches itself through a `Heap` or a `List`, which are not plain already.
                if seen.contains(&key) {
                    return true;
                }
                let has_drop = if is_enum {
                    self.enums[a.id].drop_method.is_some()
                } else {
                    self.structs[a.id].drop_method.is_some()
                };
                if has_drop {
                    return false;
                }
                seen.push(key);
                let ok = if is_enum {
                    self.enums[a.id].variants.iter().all(|v| v.fields.iter().all(|f| self.plain_in(&f.ty, seen)))
                } else {
                    self.structs[a.id].fields.iter().all(|f| self.plain_in(&f.ty, seen))
                };
                seen.pop();
                ok
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carrot_tir::IntTy;

    #[test]
    fn scalars_and_their_aggregates_are_materializable() {
        let mut g = crate::testutil::lang_globals();
        let i = Ty::Int(IntTy::I32);
        assert!(g.materializable(&i));
        assert!(g.materializable(&Ty::Array(Box::new(i.clone()), 4)));
        assert!(g.materializable(&Ty::Tuple(vec![Ty::Str, Ty::String, Ty::Bool])));
        let option = g.test_option(i.clone());
        let result = g.test_result(option, Ty::Char);
        assert!(g.materializable(&result));
    }

    #[test]
    fn heap_values_and_views_are_not() {
        let mut g = crate::testutil::lang_globals();
        let i = Ty::Int(IntTy::I32);
        assert!(!g.materializable(&Ty::Heap(Box::new(i.clone()), carrot_tir::Alloc::Global)));
        assert!(!g.materializable(&Ty::Slice(Box::new(i.clone()))));
        assert!(!g.materializable(&Ty::Ref { mutable: false, inner: Box::new(i.clone()) }));
        let option = g.test_option(Ty::Heap(Box::new(i), carrot_tir::Alloc::Global));
        assert!(!g.materializable(&option));
    }
}
