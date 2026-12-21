//! CPU instructions must be in a branch selected for an applicable target (CPU1).

use carrot_diag::{Code, Diagnostics};
use carrot_tir::target::{Arch, Target};
use carrot_tir::visit::{self, Visit};
use carrot_tir::{Builtin, Expr, ExprKind, Program};

/// Runs after CE4 folds architecture-specific branches, so target-selected fallbacks can type-check on every host.
pub fn check(program: &Program, target: Target, diags: &mut Diagnostics) {
    if target.arch == Arch::X86_64 {
        return;
    }
    let mut walk = Check { program, target, diags, closures: vec![false; program.closures.len()] };
    for (_, function) in program.functions.made().filter(|(_, f)| f.body_checked && !f.symbolic) {
        walk.block(&function.body);
    }
}

struct Check<'a> {
    program: &'a Program,
    target: Target,
    diags: &'a mut Diagnostics,
    closures: Vec<bool>,
}

impl Visit for Check<'_> {
    fn expr(&mut self, expr: &Expr) {
        let name = match expr.kind {
            ExprKind::Builtin(Builtin::CpuId, ..) => Some("__cpuid"),
            ExprKind::Builtin(Builtin::Xgetbv, ..) => Some("__xgetbv"),
            ExprKind::Closure { closure, .. } => {
                if !std::mem::replace(&mut self.closures[closure], true) {
                    self.block(&self.program.closures[closure].func.body);
                }
                None
            }
            _ => None,
        };
        if let Some(name) = name {
            self.diags.error(
                Code::CPU_ARCHITECTURE,
                expr.span,
                format!("`{name}` requires an x86-64 target, not `{}`", self.target.triple()),
            );
        }
        visit::walk_expr(self, expr);
    }
}
