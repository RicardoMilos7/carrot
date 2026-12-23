//! Which bindings of a borrowed match are copies (`spec/memory-rules.md`, MV8).
//!
//! A pattern that matches a borrowed place binds views of its parts. A view of a Copy part would show a later write to
//! the matched value, and would keep that value borrowed, although the program wrote a plain value. So the binding of a
//! Copy part is made a copy. The exception is a part whose view leaves the arm (`Option.Some(x) => Option.Some(&x)`):
//! its storage has to be the matched value's own, so that binding stays a view, and borrows the value like any other.
//!
//! This runs on the typed body, before the memory checks, which then see an ordinary local. A view that leaves the arm
//! in a way this pass does not know is therefore an error there (RT5), never a dangling view.

use crate::globals::Globals;
use carrot_tir::visit::{Visit, VisitMut, pat_locals, walk_block, walk_expr};
use carrot_tir::{self as tir, BindMode, ExprKind as K, LocalId, LocalKind, Pat, Ty};
use std::collections::HashSet;

/// Makes the bindings of Copy parts in the `match` arms of `body` copies, but for those a view of leaves the arm.
pub(super) fn copy_parts(body: &mut tir::Block, locals: &mut [tir::Local], globals: &Globals) {
    let candidate = |local: &tir::Local| local.kind == LocalKind::View && globals.is_copy(&local.ty);
    if !locals.iter().any(candidate) {
        return;
    }
    let mut parts = Parts { globals, locals, lent: HashSet::new(), exits: 0, copies: HashSet::new() };
    parts.block(body);
    let copies = parts.copies;
    for id in &copies {
        locals[id.0].kind = LocalKind::Owned;
    }
    CopyModes(copies).block(body);
}

struct Parts<'a> {
    globals: &'a Globals,
    locals: &'a [tir::Local],
    /// The locals a view was made of so far.
    lent: HashSet<LocalId>,
    /// How many places so far can carry a view out of the arm around them.
    exits: usize,
    copies: HashSet<LocalId>,
}

impl Parts<'_> {
    /// Notes that a view of the place `e` is made.
    fn lend(&mut self, e: &tir::Expr) {
        match &e.kind {
            K::Local(id) => {
                self.lent.insert(*id);
            }
            K::Field(base, _) => self.lend(base),
            K::Index(base, _) if !base.ty.is_second_class() => self.lend(base),
            _ => {}
        }
    }

    /// Whether a value of this type can keep a view it is given: a collection or a closure that holds views, or a
    /// `&mut` to one.
    fn keeps(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Ref { mutable, inner } => *mutable && inner.is_second_class() || self.keeps(inner),
            ty => ty.is_second_class() && !self.globals.is_copy(ty),
        }
    }

    /// Decides the bindings of `pat`, whose uses are all known: `leaves` says a view can get out of their scope.
    fn decide(&mut self, pat: &Pat, scrutinee: &tir::Expr, leaves: bool) {
        let mut bound = Vec::new();
        pat_locals(pat, &mut bound);
        for id in bound {
            let local = &self.locals[id.0];
            if local.kind != LocalKind::View {
                continue;
            }
            if self.globals.is_copy(&local.ty) && !(leaves && self.lent.contains(&id)) {
                self.copies.insert(id);
            } else {
                self.lend(scrutinee);
            }
        }
    }

    /// A call: its result, or an argument that keeps views, can carry a view of another argument away.
    fn call(&mut self, args: &[tir::Expr], result: &Ty) {
        let kept = args.iter().any(|a| self.keeps(&a.ty));
        self.exits += usize::from(kept);
        if kept || result.is_second_class() {
            args.iter().for_each(|a| self.lend(a));
        }
    }
}

impl Visit for Parts<'_> {
    fn block(&mut self, b: &tir::Block) {
        walk_block(self, b);
        // The bindings of a `let ... else` last to the end of the block. One a view was made of stays a view.
        for stmt in &b.stmts {
            if let tir::Stmt::Let(pat, init, Some(_)) = stmt {
                self.decide(pat, init, true);
            }
        }
    }

    fn expr(&mut self, e: &tir::Expr) {
        match &e.kind {
            K::Match(scrutinee, arms) => {
                self.expr(scrutinee);
                for arm in arms {
                    let before = self.exits;
                    if let Some(guard) = &arm.guard {
                        self.expr(guard);
                    }
                    self.expr(&arm.body);
                    let leaves = self.exits > before || arm.body.ty.is_second_class();
                    self.decide(&arm.pat, scrutinee, leaves);
                }
                return;
            }
            K::Ref { place, .. } | K::AnyView { place, .. } => self.lend(place),
            K::Slice { base, .. } => self.lend(base),
            // A raw pointer is not followed, so assume the worst.
            K::Cast(inner) if matches!(e.ty, Ty::CPtr(_)) && matches!(inner.kind, K::Ref { .. }) => self.exits += 1,
            K::ForArray { array: src, .. } | K::ForSlice { slice: src, .. } | K::ForMap { map: src, .. } => {
                self.lend(src);
            }
            K::Closure { captures, .. } => {
                for c in captures.iter().filter(|c| !c.mode.owns()) {
                    self.lent.insert(c.local);
                }
            }
            K::Call(f, args, _) => {
                self.call(args, &e.ty);
                // A borrowing parameter takes the address of a plain value argument.
                if let Some(sig) = self.globals.sigs.get(f.0) {
                    for (arg, _) in args.iter().zip(&sig.params).filter(|(_, p)| p.by_ref) {
                        self.lend(arg);
                    }
                }
            }
            K::Method(_, args) | K::Builtin(_, args) => self.call(args, &e.ty),
            K::ClosureCall { callee, args, .. } => {
                self.exits += usize::from(self.keeps(&callee.ty));
                self.call(args, &e.ty);
            }
            K::AnyCall { args, .. } => self.call(args, &e.ty),
            K::Return(Some(value)) if value.ty.is_second_class() => self.exits += 1,
            K::Break { value: Some(value), .. } if value.ty.is_second_class() => self.exits += 1,
            K::Assign(place, _) | K::OpAssign(_, place, _) if place.ty.is_second_class() => self.exits += 1,
            _ => {}
        }
        walk_expr(self, e);
    }
}

struct CopyModes(HashSet<LocalId>);

impl VisitMut for CopyModes {
    fn pat(&mut self, pat: &mut Pat) {
        match pat {
            Pat::Binding(id, mode) if self.0.contains(id) => *mode = BindMode::Copy,
            Pat::At(id, mode, inner) => {
                if self.0.contains(id) {
                    *mode = BindMode::Copy;
                }
                self.pat(inner);
            }
            Pat::Or(parts) | Pat::Product(parts) | Pat::Variant(_, parts) => {
                parts.iter_mut().for_each(|p| self.pat(p));
            }
            Pat::Slice { prefix, rest, suffix } => {
                prefix.iter_mut().chain(rest.as_deref_mut()).chain(suffix).for_each(|p| self.pat(p));
            }
            _ => {}
        }
    }
}
