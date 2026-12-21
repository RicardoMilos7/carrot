//! Compile-time checked PCM projections (`spec/miniaudio-capture.md`, issue #1298).

use super::call::call_params;
use super::{FnCx, error_expr, mk};
use crate::globals::Globals;
use carrot_diag::{Code, Span};
use carrot_syntax::ast;
use carrot_tir::{Closure, Expr, ExprKind, FloatTy, FnKind, FnSend, FnSig, IntTy, LocalKind, Ty, UnOp};

impl Globals {
    pub(crate) fn is_pcm_projection(&self, generic: usize) -> bool {
        let info = &self.generic_fns[generic];
        matches!(info.name.rsplit('.').next(), Some("project_pcm" | "route_pcm"))
            && self.std_modules.contains(&info.module)
            && self.modules[info.module].path.as_slice() == ["realtime"]
    }
}

impl FnCx<'_> {
    pub(super) fn project_pcm_call(
        &mut self,
        generic: usize,
        args: &[ast::Arg],
        explicit: &[ast::Type],
        span: Span,
    ) -> Expr {
        let info = &self.globals.generic_fns[generic];
        let name = info.name.rsplit('.').next().unwrap_or(&info.name);
        let routed = name == "route_pcm";
        let params = call_params(&self.globals.sigs[info.identity.0]);
        let Some(slots) = self.arg_slots(name, params, args, span) else {
            return self.args_then_error(args, span);
        };
        let Some(bindings) = self.explicit_bindings(name, &info.params, &info.bounds, info.hidden, explicit) else {
            return self.args_then_error(args, span);
        };
        let width = match bindings.as_slice() {
            [] => None,
            [(_, Ty::Const(value))] if !routed && (1..=8).contains(value) => Some((*value as u64, 1)),
            [(_, Ty::Const(input)), (_, Ty::Const(output))]
                if routed && (1..=8).contains(input) && (1..=8).contains(output) =>
            {
                Some((*input as u64, *output as u64))
            }
            _ => {
                self.diags.error(
                    Code::PCM_PROJECTION,
                    span,
                    "a PCM projection requires concrete input and output frame widths from 1 to 8",
                );
                return error_expr(span);
            }
        };
        let arg = &args[slots[0].expect("required projection argument")];
        if !matches!(arg.expr.kind, ast::ExprKind::Closure { .. }) {
            self.diags.error(
                Code::PCM_PROJECTION,
                arg.expr.span,
                format!("`{name}` requires a literal closure, not a callable value"),
            );
            return error_expr(span);
        }
        let f32_ty = Ty::Float(FloatTy::F32);
        let hint = width.map(|(input, output)| Ty::Fn {
            sig: FnSig {
                params: vec![Ty::Array(Box::new(f32_ty.clone()), input)],
                ret: Box::new(if routed { Ty::Array(Box::new(f32_ty.clone()), output) } else { f32_ty.clone() }),
                variadic: false,
            }
            .into(),
            kind: FnKind::Fn,
            borrowed: false,
            send: FnSend::unknown(),
        });
        // Type-check in an isolated closure table. No body or captures can become reachable in the checked
        // package or its ctlib: only the verified integer can leave this operation.
        let errors = self.diags.error_count();
        let enclosing = std::mem::take(&mut self.closures);
        let literal = self.call_arg(name, &params[0], arg, hint.as_ref());
        let scratch = std::mem::replace(&mut self.closures, enclosing);
        if self.diags.error_count() != errors {
            return error_expr(span);
        }
        let Some(projection) = checked_projection(&literal, &scratch.borrow(), routed) else {
            self.diags.error(
                Code::PCM_PROJECTION,
                arg.expr.span,
                if routed {
                    "the closure must return an array of literal in-range channels of its fixed f32 frame, each optionally negated"
                } else {
                    "the closure must return one literal in-range channel of its fixed f32 frame, optionally negated"
                },
            );
            return error_expr(span);
        };
        if width.is_some_and(|width| width != (u64::from(projection.inputs), u64::from(projection.outputs))) {
            self.diags.error(
                Code::PCM_PROJECTION,
                arg.expr.span,
                "the closure's frame width does not match the explicit width",
            );
            return error_expr(span);
        }
        let (encoded, ty) = if routed {
            (projection.encode_route(), IntTy::U64)
        } else {
            (u64::from(projection.encode_mono()), IntTy::U32)
        };
        mk(ExprKind::Int(i128::from(encoded)), Ty::Int(ty), span)
    }
}

/// A checked fixed-frame selection. Each route nibble contains a channel and sign bit.
#[derive(Debug, PartialEq, Eq)]
struct Projection {
    inputs: u8,
    outputs: u8,
    routing: u32,
}

/// Limit the amount of work even at plan creation. At playback time any number of accepted inversions is one XOR.
const INVERSION_LIMIT: usize = 16;

fn checked_projection(literal: &Expr, closures: &[Closure], routed: bool) -> Option<Projection> {
    let ExprKind::Closure { closure, captures } = &literal.kind else { return None };
    let Ty::Fn { sig, kind: FnKind::Fn, borrowed: false, .. } = &literal.ty else { return None };
    let closure = closures.get(*closure)?;
    let f32_ty = Ty::Float(FloatTy::F32);
    let [frame_ty @ Ty::Array(element, channels)] = closure.sig.params.as_slice() else { return None };
    // Match the bridge's supported channel counts, and validate the type independently of the body.
    if **element != f32_ty || !(1..=8).contains(channels) {
        return None;
    }
    let func = &closure.func;
    let [param] = func.params.as_slice() else { return None };
    let local = func.locals.get(param.0)?;
    if !captures.is_empty()
        || !closure.captures.is_empty()
        || **sig != closure.sig
        || closure.kind != FnKind::Fn
        || closure.sig.variadic
        || func.ret != *closure.sig.ret
        || !func.body_checked
        || func.symbolic
        || func.exported
        || func.locals.len() != 1
        || local.ty != *frame_ty
        || !matches!(local.kind, LocalKind::OwnParam)
        || local.mutable
        || local.by_ref
        || local.ref_param
        || !func.body.stmts.is_empty()
    {
        return None;
    }

    let tail = func.body.tail.as_deref()?;
    let selected = if routed {
        let Ty::Array(element, output) = &func.ret else { return None };
        let ExprKind::Array(elements) = &tail.kind else { return None };
        if **element != f32_ty || !(1..=8).contains(output) || *output as usize != elements.len() || tail.ty != func.ret
        {
            return None;
        }
        elements.as_slice()
    } else {
        if func.ret != f32_ty {
            return None;
        }
        std::slice::from_ref(tail)
    };
    let mut routing = 0;
    for (out, expr) in selected.iter().enumerate() {
        routing |= u32::from(checked_channel(expr, *param, frame_ty, *channels)?) << (4 * out);
    }
    Some(Projection { inputs: *channels as u8, outputs: selected.len() as u8, routing })
}

fn checked_channel(mut expr: &Expr, param: carrot_tir::LocalId, frame_ty: &Ty, channels: u64) -> Option<u8> {
    // Fail closed on every other operation, including index calculations, unbounded expressions and temporary arrays.
    for inversions in 0..=INVERSION_LIMIT {
        if expr.ty != Ty::Float(FloatTy::F32) {
            return None;
        }
        match &expr.kind {
            ExprKind::Index(base, index) => {
                let ExprKind::Int(channel) = index.kind else { return None };
                if !matches!(base.kind, ExprKind::Local(id) if id == param)
                    || base.ty != *frame_ty
                    || index.ty != Ty::Int(IntTy::Usize)
                    || !(0..i128::from(channels)).contains(&channel)
                {
                    return None;
                }
                return Some(channel as u8 | ((inversions % 2) as u8) << 3);
            }
            ExprKind::Unary(UnOp::Neg, inner) => expr = inner,
            _ => return None,
        }
    }
    None
}

impl Projection {
    /// A target-independent integer, not a native ABI record or pointer.
    fn encode_mono(&self) -> u32 {
        u32::from(self.inputs) | (self.routing << 4)
    }

    fn encode_route(&self) -> u64 {
        u64::from(self.inputs) | (u64::from(self.outputs) << 4) | (u64::from(self.routing) << 8)
    }
}
