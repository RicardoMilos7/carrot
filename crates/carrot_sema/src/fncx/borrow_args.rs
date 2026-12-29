//! Call sites (`spec/reference-parameters.md`, BP3 and BP14): an argument is written as its parameter takes it.
//! `f(x)` moves or copies, `f(&x)` borrows shared, and `f(&mut x)` borrows exclusively; `f(mut x)` is an error with the
//! fix. The signature holds the internal convention (BP14), so an argument is checked as the place or the reference its parameter takes, and handed on in that internal form: the place itself for a
//! borrowed parameter (the callee receives its address), and the value for an owned one.

use super::{FnCx, error_expr, mk};
use carrot_diag::{Applicability, Code, Span};
use carrot_syntax::ast;
use carrot_tir::place::is_place_expr;
use carrot_tir::{self as tir, ParamSig, Ty};

/// Whether `&` can be written directly before this expression without changing how it parses.
pub(super) fn prefix_safe(e: &ast::Expr) -> bool {
    use ast::ExprKind as K;
    matches!(
        e.kind,
        K::Name { .. }
            | K::SelfValue
            | K::Field(..)
            | K::TupleField(..)
            | K::Index(..)
            | K::Call(..)
            | K::Str(_)
            | K::Int(_)
            | K::Float(_)
            | K::Char(_)
            | K::Bool(_)
            | K::Unit
            | K::Interp(_)
            | K::Unary(..)
            | K::Try(_)
            | K::TypeArgs(..)
            | K::DynField(..)
            | K::StructLit(..)
            | K::Array(_)
            | K::ArrayRepeat(..)
            | K::Tuple(_)
    )
}

/// The edits that write `&` before an argument: the `&` alone where it applies to all of the argument, and
/// `&(...)` around any other expression (`a + b`, `x as T`).
fn borrow_edits(expr: &ast::Expr) -> Vec<carrot_diag::Edit> {
    let file = expr.span.file;
    let edit = |at: u32, text: &str| carrot_diag::Edit { span: Span::new(file, at, at), replacement: text.to_string() };
    if prefix_safe(expr) {
        vec![edit(expr.span.lo, "&")]
    } else {
        vec![edit(expr.span.lo, "&("), edit(expr.span.hi, ")")]
    }
}

/// `&inner` or `&mut inner`: whether it is mutable, the operand, and the span of the operator and the whitespace
/// after it.
/// The expected type of a borrowed argument's place, without an `any I`: an expected `any I` boxes the value as it
/// is checked, and a borrow of a place is a view of it instead (`FnCx::any_view_arg`).
fn any_free(hint: Option<&Ty>) -> Option<&Ty> {
    hint.filter(|t| !matches!(t, Ty::Any(_)))
}

fn peel(e: &ast::Expr) -> Option<(bool, &ast::Expr, Span)> {
    match &e.kind {
        ast::ExprKind::Unary(op @ (ast::UnOp::Ref | ast::UnOp::RefMut), inner) => {
            Some((*op == ast::UnOp::RefMut, inner, Span::new(e.span.file, e.span.lo, inner.span.lo)))
        }
        _ => None,
    }
}

impl FnCx<'_> {
    /// The place a compiler-provided function (`swap`, `replace`) takes exclusively: `&mut x` or a `&mut T`
    /// value, like the parameter of any function (BP3).
    pub(super) fn mut_place_arg(&mut self, name: &str, a: &ast::Arg) -> tir::Expr {
        let param = ParamSig {
            mut_param: true,
            exclusive: true,
            by_ref: true,
            call_form: tir::ArgForm::RefMut,
            ..ParamSig::plain(Ty::Error)
        };
        self.call_arg(name, &param, a, None)
    }

    /// Checks one argument against its parameter, as the parameter takes it (BP3). An argument the compiler wrote is
    /// checked as the place or the value it names ([`Self::compiler_arg`]).
    pub(super) fn call_arg(&mut self, name: &str, p: &ParamSig, a: &ast::Arg, hint: Option<&Ty>) -> tir::Expr {
        // One copy of a `for` entry is the argument it writes, checked with the loop variable bound (RFL25).
        if let ast::ExprKind::EachArg(each) = &a.expr.kind {
            let written = ast::Arg { expr: each.value.clone(), ..a.clone() };
            return self.with_each_item(each, a.expr.span, |cx| cx.call_arg(name, p, &written, hint));
        }
        if a.synthetic || self.generated {
            return self.compiler_arg(p, a, hint);
        }
        let form = p.call_form;
        let expr = &a.expr;
        let file = expr.span.file;
        // `mut x` is not an argument: `&mut x` borrows exclusively.
        let mut peeled = peel(expr);
        if a.mut_marker {
            let marker = a
                .mut_span
                .map_or(Span::new(file, expr.span.lo, expr.span.lo), |m| Span::new(m.file, m.lo, expr.span.lo));
            let d = self.diags.error(
                Code::SYNTAX,
                a.mut_span.unwrap_or(expr.span),
                "an argument is not marked `mut`: borrow exclusively with `&mut x` (`spec/reference-parameters.md`, BP3)",
            );
            d.label(a.mut_span.unwrap_or(expr.span), "the `mut` marker is not accepted here");
            if form == tir::ArgForm::RefMut {
                d.suggest_safe(marker, "borrow the argument exclusively with `&mut`", "&mut ");
                peeled = Some((true, expr, marker));
            } else {
                d.suggest_safe(marker, "delete the `mut` marker", "");
            }
        }
        match form {
            tir::ArgForm::Value => self.value_arg(p, a, peeled, hint),
            tir::ArgForm::Ref => self.ref_arg(name, p, a, peeled, hint),
            tir::ArgForm::RefMut => self.ref_mut_arg(name, p, a, peeled, hint),
        }
    }

    /// An argument the compiler wrote: a desugaring, a derive, a test wrapper. It names a place of the parameter's type,
    /// or a reference to one, which is read through; the parameter borrows or takes that place.
    fn compiler_arg(&mut self, p: &ParamSig, a: &ast::Arg, hint: Option<&Ty>) -> tir::Expr {
        let e = self.expr_arg(&a.expr, hint, p.mut_param);
        let Ty::Ref { inner, .. } = &e.ty else { return e };
        let through = match p.call_form {
            tir::ArgForm::Value => !matches!(
                p.ty,
                Ty::Ref { .. } | Ty::Param(_) | Ty::Projection { .. } | Ty::Error | Ty::Any(_) | Ty::Fn { .. }
            ),
            // The parameter's type is what it points to, so a `&T` value for a `&T` parameter is one level too deep.
            tir::ArgForm::Ref | tir::ArgForm::RefMut => e.ty != p.ty && p.ty != Ty::Error,
        };
        if !through {
            return e;
        }
        let (inner, span) = ((**inner).clone(), e.span);
        mk(tir::ExprKind::DerefRef(Box::new(e)), inner, span)
    }

    /// A plain argument. An `&x` where the parameter takes a value is E0003 (it removes the `&`), unless the
    /// parameter's type is itself a reference or may stand for one.
    fn value_arg(
        &mut self,
        p: &ParamSig,
        a: &ast::Arg,
        peeled: Option<(bool, &ast::Expr, Span)>,
        hint: Option<&Ty>,
    ) -> tir::Expr {
        let Some((written_mut, inner, op)) = peeled.filter(|_| !a.mut_marker) else {
            let e = self.expr_arg(&a.expr, hint, false);
            return self.instance_value_arg(e, p);
        };
        // A parameter whose type is a reference (a function value's `fn(&String)`, say) takes the borrow as its
        // value, of a place or of a temporary, as a direct call's parameter that borrows does.
        if let Ty::Ref { mutable, inner: referent } = &p.ty
            && *mutable == written_mut
        {
            let referent = (**referent).clone();
            return self.borrow_expr(inner, written_mut, Some(&referent), true, a.expr.span);
        }
        if matches!(
            p.ty,
            Ty::Ref { .. } | Ty::Param(_) | Ty::Projection { .. } | Ty::Error | Ty::Any(_) | Ty::Fn { .. }
        ) {
            return self.expr_arg(&a.expr, hint, false);
        }
        // An instance of a generic body calls the impl a bound's method resolves to, whose parameter may be a `Copy`
        // value where the interface wrote `&Self`: the template was checked against the interface, which is where
        // the written form is judged, and the borrow is dropped here.
        if !self.symbolic && self.in_generic() {
            return self.expr_arg(inner, hint, false);
        }
        let d = self.diags.error(
            Code::TYPE_MISMATCH,
            a.expr.span,
            format!("this parameter takes `{}` by value, so the argument is written without `&`", p.ty),
        );
        d.label(a.expr.span, "a borrow where a value is expected");
        d.suggest_safe(op, "pass the value itself", "");
        // The value is not passed on: moving it here would report a second error for the same mistake.
        self.expr_arg(inner, hint, false);
        error_expr(a.expr.span)
    }

    /// In an instance of generic code, a `&T` value that the template passed to a bound's `&Self` parameter reaches the
    /// impl's by-value `Copy` parameter, which is the same internal convention (BP14): the value is read through it.
    fn instance_value_arg(&mut self, e: tir::Expr, p: &ParamSig) -> tir::Expr {
        if self.symbolic || !self.in_generic() {
            return e;
        }
        match &e.ty {
            Ty::Ref { inner, .. } if **inner == p.ty && self.globals.is_copy(&p.ty) => {
                let (ty, span) = ((**inner).clone(), e.span);
                mk(tir::ExprKind::DerefRef(Box::new(e)), ty, span)
            }
            _ => e,
        }
    }

    /// `&place` or `&mut place` of a concrete type where the parameter is `&any I` or `&mut any I`: the argument views
    /// the place as an `any I` instead of moving it into a box, so the place stays usable after the call (AN3). A
    /// value that is not a place (a temporary) is boxed as before, and the box is dropped at the statement's end.
    fn any_view_arg(&mut self, e: tir::Expr, p: &ParamSig, mutable: bool) -> tir::Expr {
        if !matches!(p.ty, Ty::Any(_)) {
            return e;
        }
        let boxed = self.coerce_any(e, &p.ty);
        match boxed.kind {
            tir::ExprKind::BoxAny { value, vtable } if is_place_expr(&value) => {
                mk(tir::ExprKind::AnyView { place: value, vtable, mutable }, boxed.ty, boxed.span)
            }
            kind => tir::Expr { kind, ..boxed },
        }
    }

    /// The argument of a parameter that borrows shared: `&place`, or a `&T` value, which is reborrowed.
    fn ref_arg(
        &mut self,
        name: &str,
        p: &ParamSig,
        a: &ast::Arg,
        peeled: Option<(bool, &ast::Expr, Span)>,
        hint: Option<&Ty>,
    ) -> tir::Expr {
        let expr = &a.expr;
        if let Some((mutable, inner, op)) = peeled.filter(|_| !a.mut_marker) {
            if mutable {
                let d = self.diags.error(
                    Code::TYPE_MISMATCH,
                    expr.span,
                    format!("this parameter of `{name}` borrows shared (`&{}`); write `&`, not `&mut`", p.ty),
                );
                d.label(expr.span, "an exclusive borrow where a shared one is expected");
                d.suggest_safe(op, "borrow the argument shared", "&");
            }
            let e = self.expr_arg(inner, any_free(hint), false);
            return self.any_view_arg(e, p, false);
        }
        let e = self.expr(expr, None);
        match &e.ty {
            Ty::Ref { mutable, inner } => {
                let inner = (**inner).clone();
                if *mutable {
                    self.diags
                        .error(
                            Code::TYPE_MISMATCH,
                            expr.span,
                            format!("expected `&{}`, found `&mut {inner}`; there is no implicit conversion", p.ty),
                        )
                        .label(expr.span, "a `&mut` reference where a `&` is expected");
                }
                let span = e.span;
                mk(tir::ExprKind::DerefRef(Box::new(e)), inner, span)
            }
            Ty::Error | Ty::Never => e,
            found => {
                let d = self.diags.error(
                    Code::TYPE_MISMATCH,
                    expr.span,
                    format!("this parameter of `{name}` borrows its argument: expected `&{}`, found `{found}`", p.ty),
                );
                // Only propose the edit when the checked operand agrees with the parameter's pointee.
                // A failed or still-unresolved generic match is not proof that adding a borrow fixes the call.
                if found == &p.ty || hint == Some(found) {
                    d.label(expr.span, "write `&` to borrow it");
                    d.suggest_edits("borrow the argument", borrow_edits(expr), Applicability::MachineApplicable);
                } else {
                    d.label(expr.span, "the argument does not match the borrowed parameter type");
                }
                e
            }
        }
    }

    /// The argument of a parameter that borrows exclusively: `&mut place`, or a `&mut T` value, which is reborrowed.
    /// The place must be mutable (MU3); the caller checks that once the argument is in its internal form.
    fn ref_mut_arg(
        &mut self,
        name: &str,
        p: &ParamSig,
        a: &ast::Arg,
        peeled: Option<(bool, &ast::Expr, Span)>,
        hint: Option<&Ty>,
    ) -> tir::Expr {
        let expr = &a.expr;
        if let Some((mutable, inner, op)) = peeled {
            if !mutable {
                let d = self.diags.error(
                    Code::TYPE_MISMATCH,
                    expr.span,
                    format!("this parameter of `{name}` borrows exclusively (`&mut`); write `&mut`, not `&`"),
                );
                d.label(expr.span, "a shared borrow where an exclusive one is expected");
                d.suggest_safe(op, "borrow the argument exclusively", "&mut ");
            }
            let e = self.expr_arg(inner, any_free(hint), true);
            return self.any_view_arg(e, p, true);
        }
        let e = self.expr_arg(expr, None, true);
        match &e.ty {
            Ty::Ref { mutable: true, inner } => {
                let inner = (**inner).clone();
                let span = e.span;
                mk(tir::ExprKind::DerefRef(Box::new(e)), inner, span)
            }
            Ty::Ref { mutable: false, inner } => {
                self.diags
                    .error(
                        Code::TYPE_MISMATCH,
                        expr.span,
                        format!("expected `&mut {inner}`, found `&{inner}`; there is no implicit conversion"),
                    )
                    .label(expr.span, "a `&` reference where a `&mut` is expected");
                error_expr(expr.span)
            }
            Ty::Error | Ty::Never => e,
            found => {
                let d = self.diags.error(
                    Code::TYPE_MISMATCH,
                    expr.span,
                    format!(
                        "this parameter of `{name}` borrows its argument exclusively: expected `&mut {}`, found `{found}`",
                        p.ty
                    ),
                );
                if (found == &p.ty || hint == Some(found) || p.ty == Ty::Error)
                    && is_place_expr(&e)
                    && prefix_safe(expr)
                {
                    d.label(expr.span, "write `&mut` to borrow it");
                    d.suggest_with(
                        Span::new(expr.span.file, expr.span.lo, expr.span.lo),
                        "borrow the argument exclusively",
                        "&mut ",
                        Applicability::MachineApplicable,
                    );
                } else {
                    d.label(expr.span, "the argument must be a mutable place of the borrowed parameter type");
                }
                if is_place_expr(&e) { e } else { error_expr(expr.span) }
            }
        }
    }
}
