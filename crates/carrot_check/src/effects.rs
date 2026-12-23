//! Field projections that a call may read or mutate through an exclusive parameter (RF5).
//! This is an interface summary, not access to another function's body at its call sites.
//! Imprecise aliasing and opaque operations widen to the owner rather than assuming disjointness.
use carrot_tir::visit::Visit;
use carrot_tir::{self as tir, Expr, ExprKind as K, Function, LazyVec, Signature, TypeDefs};

pub(crate) type Accesses = Vec<(usize, Vec<usize>, bool)>;

/// Only functions with an exclusive, borrowed aggregate parameter benefit from this extra pass.
pub(crate) fn infer(
    sigs: &LazyVec<'static, Signature>,
    sig: &Signature,
    f: &Function,
    defs: TypeDefs,
) -> Option<Accesses> {
    if !sig.params.iter().any(|p| p.exclusive && !p.own && matches!(p.ty, tir::Ty::Struct(_) | tir::Ty::Tuple(_))) {
        return None;
    }
    let mut scan = Scan { sigs, sig, f, defs, effects: Vec::new() };
    scan.block(&f.body);
    scan.effects.sort_unstable();
    Some(scan.effects)
}

struct Scan<'a> {
    sigs: &'a LazyVec<'static, Signature>,
    sig: &'a Signature,
    f: &'a Function,
    defs: TypeDefs<'a>,
    effects: Accesses,
}

impl Scan<'_> {
    fn record(&mut self, local: tir::LocalId, mut path: Vec<usize>, write: bool) {
        let Some(i) = self.f.params.iter().position(|&id| id == local) else { return };
        let p = &self.sig.params[i];
        if !p.exclusive || p.own || !matches!(p.ty, tir::Ty::Struct(_) | tir::Ty::Tuple(_)) {
            return;
        }
        // An unknown index already has an empty path. Bound recursive projection compositions;
        // shortening a prefix can only introduce conservative overlaps.
        path.truncate(8);
        if self.effects.iter().any(|(param, seen, w)| *param == i && (*w || !write) && path.starts_with(seen)) {
            return;
        }
        self.effects.retain(|(param, seen, w)| *param != i || (!write && *w) || !seen.starts_with(&path));
        self.effects.push((i, path, write));
    }

    fn result_place(&mut self, e: &Expr, suffix: &[usize], write: bool) {
        if let Some((id, mut path, direct)) = tir::place::tir_place(e) {
            if direct {
                path.extend_from_slice(suffix);
            }
            self.record(id, path, write);
            self.parts(e);
        } else {
            self.expr(e);
        }
    }

    /// The base of a direct field designates its address; evaluating it isn't a read of all its siblings.
    fn parts(&mut self, e: &Expr) {
        match &e.kind {
            K::Local(_) => {}
            K::Field(x, _) | K::Deref(x) | K::DerefRef(x) | K::PtrDeref(x) => self.parts(x),
            K::Index(x, i) => {
                self.parts(x);
                self.expr(i);
            }
            _ => self.expr(e),
        }
    }
}

/// Whether a copy of a value of this type is enough to write to what the value reaches: a `&mut`, or a raw pointer,
/// which a method of a collection writes its elements through (`*(self.ptr + i) = value`).
fn can_write_through(defs: TypeDefs, ty: &tir::Ty) -> bool {
    use tir::Ty;
    match ty {
        Ty::Ref { mutable, .. } => *mutable,
        Ty::CPtr(_) => true,
        // Only a Copy value is read out of a borrowed one, so this ends: a Copy type does not contain itself.
        _ if !defs.is_copy(ty) => false,
        Ty::Array(inner, _) => can_write_through(defs, inner),
        Ty::Tuple(parts) => parts.iter().any(|t| can_write_through(defs, t)),
        Ty::Struct(adt) => defs.structs[adt.id].fields.iter().any(|f| can_write_through(defs, &f.ty)),
        Ty::Enum(adt) => {
            defs.enums[adt.id].variants.iter().flat_map(|v| &v.fields).any(|f| can_write_through(defs, &f.ty))
        }
        _ => false,
    }
}

impl Visit for Scan<'_> {
    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            K::Local(id) => {
                // A reference value that escapes into a local/closure could later be used to
                // write an arbitrary field, even when this particular expression only copies it.
                self.record(*id, Vec::new(), can_write_through(self.defs, &e.ty));
            }
            K::Field(..) | K::Deref(..) | K::DerefRef(..) | K::Index(..) | K::PtrDeref(..)
                if tir::place::tir_place(e).is_some() =>
            {
                self.result_place(e, &[], can_write_through(self.defs, &e.ty))
            }
            K::Assign(place, value) | K::OpAssign(_, place, value) | K::CompoundAssign(_, place, value) => {
                self.result_place(place, &[], true);
                self.expr(value);
            }
            K::Ref { place, mutable } | K::AnyView { place, mutable, .. } => self.result_place(place, &[], *mutable),
            K::Closure { captures, .. } => {
                for c in captures {
                    self.record(c.local, Vec::new(), !matches!(c.mode, tir::CaptureMode::Borrow));
                }
            }
            K::Call(id, args, _) => {
                let sig = &self.sigs[id.0];
                for (i, arg) in args.iter().enumerate() {
                    let Some(param) = sig.params.get(i) else {
                        self.expr(arg);
                        continue;
                    };
                    if param.exclusive
                        && !param.own
                        && matches!(param.ty, tir::Ty::Struct(_) | tir::Ty::Tuple(_))
                        && let Some(effects) = &sig.borrow_accesses
                    {
                        self.parts(arg);
                        for (p, suffix, write) in effects {
                            if *p == i {
                                self.result_place(arg, suffix, *write);
                            }
                        }
                    } else {
                        self.result_place(arg, &[], param.exclusive);
                    }
                }
            }
            K::Method(m, args) => {
                for (i, arg) in args.iter().enumerate() {
                    self.result_place(arg, &[], (i == 0 && m.mutates_receiver()) || m.owns_argument(i));
                }
            }
            // Intrinsics, indirect/dynamic calls, FFI and closures may have no field summary.
            // Treat any place handed to such an operation as accessible in full.
            K::Builtin(_, args) | K::ExternCall(_, args) => {
                args.iter().for_each(|arg| self.result_place(arg, &[], true))
            }
            K::ClosureCall { callee, args, .. } => {
                self.result_place(callee, &[], true);
                args.iter().for_each(|arg| self.result_place(arg, &[], true));
            }
            K::AnyCall { recv, args, .. } => {
                self.result_place(recv, &[], true);
                args.iter().for_each(|arg| self.result_place(arg, &[], true));
            }
            _ => tir::visit::walk_expr(self, e),
        }
    }
}
