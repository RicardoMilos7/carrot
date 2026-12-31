//! Closure bodies and values: the boxed capture record, the indirect call, and the record's destructor.
//!
//! A closure value is `{ code: ptr, env: ptr, drop: ptr }`. `code` points at the body function, whose first
//! parameter is the capture record; `drop` takes the record, drops the moved-in captures, and frees it. `drop` is null
//! when the value owns no record: the closure captures nothing (then `env` is null too), its record is in the frame of
//! the function that made it, or the value is a view of another closure (CL12). Nothing is destroyed or freed then. The body
//! borrows borrowed captures through pointers stored in the record (`spec/memory-rules.md` CL1-CL9).

use super::{Codegen, GenResult, Mode, llvm_err, undef};
use carrot_tir::{self as tir, CaptureMode, FnKind, LocalKind, Ty};
use inkwell::AddressSpace;
use inkwell::attributes::{Attribute, AttributeLoc};
use inkwell::module::Linkage;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, StructType};
use inkwell::values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, StructValue};
use std::collections::{HashMap, HashSet};

/// The locals of `body` bound to a closure expression by a `let`, with the closure, and then used only as the callee of an `Fn` or
/// `FnMut` call, there or in a closure that borrows them. Any other mention (an argument, a return, an owning capture,
/// a borrow, an assignment) could keep the value.
fn called_only(closures: &[tir::Closure], body: &tir::Block) -> HashMap<tir::LocalId, usize> {
    use tir::ExprKind as K;
    use tir::visit::{Visit, walk_block, walk_expr};
    struct Uses<'p> {
        closures: &'p [tir::Closure],
        bound: HashMap<tir::LocalId, usize>,
        kept: HashSet<tir::LocalId>,
    }
    impl Visit for Uses<'_> {
        fn block(&mut self, b: &tir::Block) {
            for s in &b.stmts {
                if let tir::Stmt::Let(tir::Pat::Binding(local, _), init, None) = s
                    && let K::Closure { closure, .. } = &init.kind
                {
                    self.bound.insert(*local, *closure);
                }
            }
            walk_block(self, b);
        }
        fn expr(&mut self, e: &tir::Expr) {
            match &e.kind {
                K::Local(local) => {
                    self.kept.insert(*local);
                }
                K::Closure { closure, captures } => {
                    let closure = &self.closures[*closure];
                    // A borrowed closure outlives the one that borrows it, so it is enough that the body only calls it.
                    let calls = captures.iter().any(|c| !c.mode.owns() && matches!(c.ty, Ty::Fn { .. }));
                    let inner = calls.then(|| uses_of(self.closures, &closure.func.body).kept);
                    for (outer, local) in captures.iter().zip(closure.captures.iter().map(|c| c.local)) {
                        let only_called =
                            !outer.mode.owns() && inner.as_ref().is_some_and(|kept| !kept.contains(&local));
                        if !only_called {
                            self.kept.insert(outer.local);
                        }
                    }
                }
                K::ClosureCall { callee, args, kind }
                    if *kind != FnKind::FnOnce && matches!(callee.kind, K::Local(_)) =>
                {
                    args.iter().for_each(|a| self.expr(a));
                }
                _ => walk_expr(self, e),
            }
        }
    }
    fn uses_of<'p>(closures: &'p [tir::Closure], body: &tir::Block) -> Uses<'p> {
        let mut uses = Uses { closures, bound: HashMap::new(), kept: HashSet::new() };
        uses.block(body);
        uses
    }
    let mut uses = uses_of(closures, body);
    uses.bound.retain(|local, _| !uses.kept.contains(local));
    uses.bound
}

/// A conservative intraprocedural no-escape proof for a by-value closure argument. Moving the
/// parameter into an ordinary `let` preserves its identity; the only other permitted use is as
/// the callee of an Fn/FnMut call. Anything retained, forwarded, assigned, borrowed through an
/// unknown alias, captured, returned, consumed, or placed in an aggregate keeps the heap ABI.
fn callback_called_only(callee: &tir::Function, param: tir::LocalId) -> bool {
    use tir::ExprKind as K;
    use tir::visit::{Visit, walk_expr};
    struct Uses<'p> {
        locals: &'p [tir::Local],
        aliases: HashSet<tir::LocalId>,
        budget: usize,
        safe: bool,
    }
    impl Visit for Uses<'_> {
        fn block(&mut self, body: &tir::Block) {
            for stmt in &body.stmts {
                if !self.safe || self.budget == 0 {
                    self.safe = false;
                    return;
                }
                self.budget -= 1;
                match stmt {
                    tir::Stmt::Let(tir::Pat::Binding(id, tir::BindMode::Move), init, None)
                        if matches!(init.kind, K::Local(src) if self.aliases.contains(&src))
                            && self.locals[id.0].kind == LocalKind::Owned
                            && matches!(self.locals[id.0].ty, Ty::Fn { .. }) =>
                    {
                        self.aliases.insert(*id);
                    }
                    tir::Stmt::Let(_, init, other) => {
                        self.expr(init);
                        if let Some(other) = other {
                            self.block(other);
                        }
                    }
                    tir::Stmt::Expr(expr) => self.expr(expr),
                }
            }
            if let Some(tail) = &body.tail {
                self.expr(tail);
            }
        }
        fn expr(&mut self, expr: &tir::Expr) {
            if !self.safe || self.budget == 0 {
                self.safe = false;
                return;
            }
            self.budget -= 1;
            match &expr.kind {
                K::Local(id) if self.aliases.contains(id) => self.safe = false,
                K::Closure { captures, .. } if captures.iter().any(|c| self.aliases.contains(&c.local)) => {
                    self.safe = false;
                }
                K::ClosureCall { callee, kind, args }
                    if *kind != FnKind::FnOnce && matches!(callee.kind, K::Local(id) if self.aliases.contains(&id)) =>
                {
                    args.iter().for_each(|arg| self.expr(arg));
                }
                _ => walk_expr(self, expr),
            }
        }
    }
    let mut uses = Uses { locals: &callee.locals, aliases: HashSet::from([param]), budget: 512, safe: true };
    uses.block(&callee.body);
    uses.safe
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    /// Expose a bounded number of likely comparator bodies to LLVM. An erased FnMut still
    /// carries its environment and a dynamic target: functions supplied by an archive or a
    /// different caller must keep working. Large target sets keep the original indirect call.
    /// Ignore large bodies: duplicating them into calling units burns compile time and the
    /// inliner is unlikely to remove those calls.
    pub(super) fn find_comparator_targets(&mut self, reached: &[bool]) {
        if !self.speed_versions
            || self.library
            || self.debug.is_some()
            || self.partition.is_some_and(|(plan, _)| plan.caches_unit_ir())
        {
            // The optional pre-lowering disk cache does not fingerprint speculative callees.
            return;
        }
        let program = self.program;
        for (i, clos) in program.closures.iter().enumerate() {
            if !reached[i]
                || clos.kind == FnKind::FnOnce
                || !matches!(&*clos.sig.ret, Ty::Enum(ty) if ty.name.as_ref() == "std.cmp.Ordering")
                || !matches!(clos.sig.params.as_slice(), [a @ Ty::Ref { mutable: false, .. }, b] if a == b)
                || crate::partition::expressions(&clos.func.body, 64) > 64
            {
                continue;
            }
            let candidates = self.comparator_targets.entry(&clos.sig).or_default();
            if candidates.len() < 3 {
                candidates.push(i);
            }
        }
        self.comparator_targets.retain(|_, v| v.len() <= 2);
    }

    /// Unlike unobserved, unit-local closure addresses, addresses used in an identity guard
    /// must coincide across independently generated units. Only give used definitions this
    /// linkage: unused internal declarations are removed at the end of unit lowering.
    pub(super) fn share_comparator_target(&self, index: usize) {
        let Some((plan, _)) = self.partition else { return };
        let clos = &self.program.closures[index];
        if !self.comparator_targets.get(&clos.sig).is_some_and(|v| v.contains(&index)) {
            return;
        }
        let value = self.closure_funcs[index];
        let name = format!("{}.cmp.{}", plan.prefix, clos.name);
        let global = value.as_global_value();
        global.set_name(&name);
        global.set_visibility(inkwell::GlobalVisibility::Hidden);
        value.set_linkage(Linkage::LinkOnceODR);
        if self.windows {
            let comdat = self.module.get_or_insert_comdat(&name);
            comdat.set_selection_kind(inkwell::comdat::ComdatSelectionKind::Any);
            global.set_comdat(comdat);
        }
    }

    /// The capture record's LLVM type: a pointer for each borrowed capture, the value itself for each moved one.
    pub(super) fn closure_env_ty(&self, clos: &tir::Closure) -> StructType<'ctx> {
        let ptr = self.cx.ptr_type(AddressSpace::default());
        let fields: Vec<BasicTypeEnum<'ctx>> = clos
            .captures
            .iter()
            .map(|c| match c.mode {
                CaptureMode::Move | CaptureMode::MoveMut => self.storage_ty(&c.ty),
                CaptureMode::Borrow | CaptureMode::BorrowMut => ptr.into(),
            })
            .collect();
        self.cx.struct_type(&fields, false)
    }

    /// Declares the body and destructor function of every closure.
    pub(super) fn declare_closures(&mut self) -> GenResult<()> {
        let ptr = self.cx.ptr_type(AddressSpace::default());
        let program = self.program;
        for clos in &program.closures {
            // The record pointer, then the call's consumed flag (an `FnOnce` call destroys the record), then the
            // closure's own parameters.
            let mut params: Vec<BasicMetadataTypeEnum<'ctx>> = vec![ptr.into(), self.cx.bool_type().into()];
            for p in &clos.sig.params {
                if let Some(t) = self.carrot_param_type(p, false) {
                    params.push(t.into());
                }
            }
            let ret = self.llvm_ty(&clos.sig.ret);
            let fn_ty = match ret {
                Some(t) => t.fn_type(&params, false),
                None => self.cx.void_type().fn_type(&params, false),
            };
            let name = format!("carrot.{}", clos.name);
            let value = self.module.add_function(&name, fn_ty, Some(Linkage::Internal));
            self.closure_funcs.push(value);
            let drop_ty = self.cx.void_type().fn_type(&[ptr.into()], false);
            let drop = self.module.add_function(&format!("{name}.drop"), drop_ty, Some(Linkage::Internal));
            self.closure_drops.push(drop);
        }
        Ok(())
    }

    /// Generates every capture-record destructor: it drops the moved-in captures and frees the record. A closure
    /// with no dropped captures still frees the record.
    pub(super) fn define_closure_drops(&mut self, reached: &[bool]) -> GenResult<()> {
        for i in 0..self.program.closures.len() {
            if reached[i] {
                self.define_closure_drop(i)?;
            } else {
                // Nothing emitted creates the closure, so nothing names its destructor.
                self.dead_function(self.closure_drops[i])?;
            }
        }
        Ok(())
    }

    /// Generates the capture-record destructor of closure `i`.
    pub(super) fn define_closure_drop(&mut self, i: usize) -> GenResult<()> {
        let program = self.program;
        let clos = &program.closures[i];
        let value = self.closure_drops[i];
        self.start_glue(value)?;
        let env = value.get_nth_param(0).expect("the destructor takes a record").into_pointer_value();
        let env_ty = self.closure_env_ty(clos);
        for (k, c) in clos.captures.iter().enumerate() {
            if !c.mode.owns() || !self.needs_drop(&c.ty) || self.llvm_ty(&c.ty).is_none() {
                continue;
            }
            let field = self.builder.build_struct_gep(env_ty, env, k as u32, "").map_err(llvm_err)?;
            self.drop_value(field, &c.ty)?;
        }
        self.builder.build_call(self.rt.free, &[env.into()], "").map_err(llvm_err)?;
        self.finish_glue()
    }

    /// Generates one closure body. The body's capture locals read from the record; a `FnOnce` body owns the
    /// record and frees it after dropping whatever captures remain. A `Fn`/`FnMut` body keeps the record for
    /// repeated calls, but destroys it when the call consumed a value weakened to `FnOnce`.
    pub(super) fn closure_body(
        &mut self,
        value: FunctionValue<'ctx>,
        index: usize,
        clos: &'a tir::Closure,
    ) -> GenResult<()> {
        let entry = self.cx.append_basic_block(value, "entry");
        let body = self.cx.append_basic_block(value, "body");
        self.entry_builder.position_at_end(entry);
        self.builder.position_at_end(body);
        // The prologue stores the parameters before the subprogram exists; without this, those stores would carry
        // the previous function's source location, which LLVM's verifier rejects.
        if self.debug.is_some() {
            self.builder.unset_current_debug_location();
        }
        self.function = Some(value);
        self.closure_index = Some(index);
        self.locals = &clos.func.locals;
        self.body = Some(&clos.func.body);
        self.local_closures = None;
        self.ret = &clos.func.ret;
        self.return_cleanup.clear();
        self.return_slot = None;
        self.return_env = None;
        self.return_consume = None;
        self.loops.clear();
        self.temps = vec![Vec::new()];
        self.slots.clear();
        self.scopes = Vec::new();
        self.flags.clear();
        self.dead_locals.clear();
        self.bounds_facts.clear();
        for moved in &clos.func.memory.moved {
            if moved.always_dead {
                self.dead_locals.insert(moved.local);
            }
        }
        for moved in &clos.func.memory.moved {
            if self.dead_locals.contains(&moved.local) {
                continue;
            }
            let flag = self.entry_builder.build_alloca(self.cx.bool_type(), "moved").map_err(llvm_err)?;
            let one = self.cx.bool_type().const_int(1, false);
            self.entry_builder.build_store(flag, one).map_err(llvm_err)?;
            self.flags.push((moved.clone(), flag));
        }
        for (i, local) in clos.func.locals.iter().enumerate() {
            let slot = match self.llvm_ty(&local.ty) {
                Some(t)
                    if !local.by_ref
                        && !(self.indirect_carrot_param(t) && clos.func.params.contains(&tir::LocalId(i))) =>
                {
                    Some(self.alloca(t, &local.name)?)
                }
                _ => None,
            };
            self.slots.push(slot);
        }
        // The record is the first parameter and the consumed flag the second; capture i is field i.
        let env = value.get_nth_param(0).expect("a closure body takes its record").into_pointer_value();
        let consumed = value.get_nth_param(1).expect("a closure body takes its consumed flag").into_int_value();
        if clos.captures.is_empty() {
            // There is no record to destroy (`closure_value`).
        } else if clos.kind == FnKind::FnOnce {
            // The call transferred the record to this body; an early `return` frees it too.
            self.return_env = Some(env);
        } else {
            // The same body serves `Fn`/`FnMut` calls, which keep the record, and an `FnOnce` call through a
            // weakened type, which consumes it. The destructor runs on both the early and the normal exit.
            self.return_consume = Some((env, self.closure_drops[index], consumed));
        }
        let env_ty = self.closure_env_ty(clos);
        let ptr_ty = self.cx.ptr_type(AddressSpace::default());
        for (i, c) in clos.captures.iter().enumerate() {
            let field = self.builder.build_struct_gep(env_ty, env, i as u32, "").map_err(llvm_err)?;
            let slot = match c.mode {
                CaptureMode::Borrow | CaptureMode::BorrowMut => {
                    self.builder.build_load(ptr_ty, field, "").map_err(llvm_err)?.into_pointer_value()
                }
                CaptureMode::Move | CaptureMode::MoveMut => field,
            };
            self.slots[c.local.0] = Some(slot);
        }
        // The explicit parameters follow the record and the flag.
        let mut arg_index = 2;
        for p in &clos.func.params {
            let Some(t) = self.llvm_ty(&clos.func.locals[p.0].ty) else { continue };
            let arg = value.get_nth_param(arg_index).expect("parameter count matches the signature");
            arg_index += 1;
            if self.indirect_carrot_param(t) {
                self.slots[p.0] = Some(arg.into_pointer_value());
            } else if let Some(slot) = self.slots[p.0] {
                self.builder.build_store(slot, arg).map_err(llvm_err)?;
            }
        }
        // The closure's own parameters and the captures a `FnOnce` body owns are dropped at the end.
        let owned: Vec<tir::LocalId> = clos
            .func
            .locals
            .iter()
            .enumerate()
            .filter(|(_, l)| l.kind == LocalKind::OwnParam)
            .map(|(i, _)| tir::LocalId(i))
            .collect();
        self.scopes.push(owned);
        self.debug_entry = Some(entry);
        self.debug_function(value, &clos.func);
        // The captures and the parameters were stored above, so their debug locations start here (DBG4).
        for c in &clos.captures {
            self.debug_reopen(c.local);
        }
        for p in &clos.func.params {
            self.debug_reopen(*p);
        }
        self.debug_at(clos.func.span);
        let result = self.block(&clos.func.body, Mode::Move)?;
        self.free_temps_from(0)?;
        self.drop_scope(0)?;
        if clos.captures.is_empty() {
            // No record.
        } else if clos.kind == FnKind::FnOnce {
            self.builder.build_call(self.rt.free, &[env.into()], "").map_err(llvm_err)?;
        } else {
            self.destroy_if_consumed(env, self.closure_drops[index], consumed)?;
        }
        match self.llvm_ty(&clos.func.ret) {
            Some(_) => match result {
                Some(v) => self.builder.build_return(Some(&v)).map_err(llvm_err)?,
                None => self.builder.build_unreachable().map_err(llvm_err)?,
            },
            None => self.builder.build_return(None).map_err(llvm_err)?,
        };
        self.entry_builder.build_unconditional_branch(body).map_err(llvm_err)?;
        Ok(())
    }

    /// Whether the closure `index`, bound to `local`, can keep its capture record in the function's frame: the
    /// function only calls it, so no copy of the value outlives the frame, and no call or capture takes the record.
    pub(super) fn stays_local(&mut self, local: tir::LocalId, index: usize) -> bool {
        let program = self.program;
        let clos = &program.closures[index];
        if clos.kind == FnKind::FnOnce || clos.captures.iter().any(|c| c.mode.owns() && self.needs_drop(&c.ty)) {
            return false;
        }
        let Some(body) = self.body else { return false };
        self.local_closures.get_or_insert_with(|| called_only(&program.closures, body)).contains_key(&local)
    }

    /// A borrowed literal passed directly to a proven synchronous call-only parameter can lend
    /// its own frame record. A call in a loop reuses that slot only after the previous invocation
    /// returned. The existing closure-view ABI handles its null destructor; no owned destructor
    /// is suppressed. Archive/IR-cache lowering must not speculate on a non-fingerprinted callee.
    pub(super) fn call_local_closure(&self, callee: &tir::Function, param: tir::LocalId, value: &tir::Expr) -> bool {
        let tir::ExprKind::Closure { closure, captures } = &value.kind else { return false };
        let local = &callee.locals[param.0];
        let clos = &self.program.closures[*closure];
        if !callee.body_checked
            || callee.symbolic
            || callee.exported
            || local.kind != LocalKind::OwnParam
            || local.by_ref
            || local.ref_param
            || !matches!(value.ty, Ty::Fn { borrowed: true, .. })
            || !matches!(local.ty, Ty::Fn { borrowed: true, .. })
            || clos.kind == FnKind::FnOnce
            || clos.sig.ret.is_second_class()
            || callee.ret.is_second_class()
            || captures.is_empty()
            || captures.iter().any(|capture| capture.mode.owns())
            || self.partition.is_some_and(|(plan, _)| plan.caches_unit_ir())
            || self.library
        {
            return false;
        }
        callback_called_only(callee, param)
    }

    /// Builds a closure value: makes its capture record, fills it, and pairs it with the body and its destructor.
    /// The record is allocated, or, with `in_frame` ([`Codegen::stays_local`]), a slot of the function's frame. A closure
    /// that captures nothing has no record.
    /// The optimizer then sees the captures and the called body, and inlines it like any other local function.
    pub(super) fn closure_value(
        &mut self,
        index: usize,
        captures: &[tir::Capture],
        in_frame: bool,
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let program = self.program;
        let clos = &program.closures[index];
        let env_ty = self.closure_env_ty(clos);
        let size = self.target_data.get_abi_size(&env_ty).max(1);
        let size = self.usize_ty.const_int(size, false);
        let ptr_ty = self.cx.ptr_type(AddressSpace::default());
        let env = if captures.is_empty() {
            ptr_ty.const_null()
        } else if in_frame {
            // Its callers are all in this function, so its body is worth more of the inliner's budget.
            let hint = self.cx.create_enum_attribute(Attribute::get_named_enum_kind_id("inlinehint"), 0);
            self.closure_funcs[index].add_attribute(AttributeLoc::Function, hint);
            self.alloca(env_ty.into(), "closure.record")?
        } else {
            self.global_alloc(size, None)?
        };
        for (i, c) in captures.iter().enumerate() {
            let field = self.builder.build_struct_gep(env_ty, env, i as u32, "").map_err(llvm_err)?;
            match c.mode {
                CaptureMode::Borrow | CaptureMode::BorrowMut => {
                    let ptr = self.slots[c.local.0].unwrap_or_else(|| ptr_ty.const_null());
                    self.builder.build_store(field, ptr).map_err(llvm_err)?;
                    if let Some(&known) = self.local_closures.as_ref().and_then(|locals| locals.get(&c.local)) {
                        self.captured_closures.insert((index, clos.captures[i].local), known);
                    }
                }
                CaptureMode::Move | CaptureMode::MoveMut => {
                    if let Some(t) = self.llvm_ty(&c.ty) {
                        let Some(slot) = self.slots[c.local.0] else {
                            // A value-less capture (a unit local) stores nothing.
                            continue;
                        };
                        let v = self.builder.build_load(t, slot, "").map_err(llvm_err)?;
                        if !self.is_copy(&c.ty) {
                            self.mark_moved(c.local, &[]);
                        }
                        self.builder.build_store(field, v).map_err(llvm_err)?;
                    }
                }
            }
        }
        let mut value = undef(self.closure_ty.into()).into_struct_value();
        let code = self.closure_funcs[index].as_global_value().as_pointer_value();
        let drop = if in_frame || captures.is_empty() {
            ptr_ty.const_null()
        } else {
            self.closure_drops[index].as_global_value().as_pointer_value()
        };
        value = self.builder.build_insert_value(value, code, 0, "").map_err(llvm_err)?.into_struct_value();
        value = self.builder.build_insert_value(value, env, 1, "").map_err(llvm_err)?.into_struct_value();
        value = self.builder.build_insert_value(value, drop, 2, "").map_err(llvm_err)?.into_struct_value();
        Ok(Some(value.into()))
    }

    /// A view of the closure that `value` refers to (CL12): the same code and record, without the destructor.
    pub(super) fn closure_view(&mut self, value: &'a tir::Expr) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let v = self.expr_mode(value, Mode::Use)?;
        let place = self.need(v, &value.ty).into_pointer_value();
        let closure = self.builder.build_load(self.closure_ty, place, "closure").map_err(llvm_err)?.into_struct_value();
        let none = self.cx.ptr_type(AddressSpace::default()).const_null();
        let view = self.builder.build_insert_value(closure, none, 2, "closure.view").map_err(llvm_err)?;
        Ok(Some(view.into_struct_value().into()))
    }

    /// Calls a closure through its value: `code(env, args...)`. `FnOnce` consumes the closure; the body frees
    /// the record.
    pub(super) fn closure_call(
        &mut self,
        callee: &'a tir::Expr,
        args: &'a [tir::Expr],
        kind: FnKind,
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        if let Ty::CPtr(inner) = &callee.ty
            && let Ty::Fn { sig, .. } = &**inner
        {
            let pointer = self.expr_mode(callee, Mode::Use)?;
            let pointer = self.need(pointer, &callee.ty).into_pointer_value();
            return self.c_call(pointer, &sig.params, &sig.ret, sig.variadic, args);
        }
        let mode = if kind == FnKind::FnOnce { Mode::Move } else { Mode::Use };
        let callee_v = self.expr_mode(callee, mode)?;
        // An `Fn` or `FnMut` closure that is not a place (`make(4)(4)`) is borrowed by the call and owned by no
        // one, so it is a temporary of the statement and its capture record is freed at the end (DR5).
        if kind != FnKind::FnOnce && !super::place::is_lvalue(callee) {
            self.add_temp_value(callee_v, &callee.ty)?;
        }
        // A `FnOnce` value is the caller's until the call takes it: an argument that leaves must still drop it.
        let held = if kind == FnKind::FnOnce && args.iter().any(super::expr::may_leave) {
            self.hold_argument(callee_v, &callee.ty)?
        } else {
            None
        };
        let mut callee_v = self.need(callee_v, &callee.ty).into_struct_value();
        // The optimizer sees which closure a local of this function is, but not which one a capture is.
        if let tir::ExprKind::Local(local) = callee.kind
            && let Some(known) = self.closure_index.and_then(|c| self.captured_closures.get(&(c, local)))
        {
            let code = self.closure_funcs[*known].as_global_value().as_pointer_value();
            let known = self.builder.build_insert_value(callee_v, code, 0, "").map_err(llvm_err)?;
            callee_v = known.into_struct_value();
        }
        let mut values = Vec::new();
        let parts: Vec<&'a tir::Expr> = args.iter().collect();
        for (a, v) in args.iter().zip(self.move_parts(&parts)?) {
            if self.llvm_ty(&a.ty).is_some() {
                values.push(self.carrot_arg(self.need(v, &a.ty))?);
            }
        }
        self.release_arguments(held.into_iter().collect())?;
        self.call_closure_with(callee_v, &callee.ty, kind, &values)
    }

    /// Calls a closure value with arguments that are already LLVM values. A built-in operation that takes a
    /// closure and hands it borrowed places (`Map.retain`) passes the addresses itself.
    pub(super) fn call_closure_with(
        &mut self,
        value: StructValue<'ctx>,
        closure_ty: &Ty,
        kind: FnKind,
        args: &[BasicMetadataValueEnum<'ctx>],
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let code = self.builder.build_extract_value(value, 0, "closure.code").map_err(llvm_err)?;
        let env = self.builder.build_extract_value(value, 1, "closure.env").map_err(llvm_err)?;
        let Ty::Fn { sig, .. } = closure_ty else {
            return Err("internal error: a closure call on a non-closure type".into());
        };
        let ptr_ty = self.cx.ptr_type(AddressSpace::default());
        let mut params: Vec<BasicMetadataTypeEnum<'ctx>> = vec![ptr_ty.into(), self.cx.bool_type().into()];
        for p in &sig.params {
            if let Some(t) = self.carrot_param_type(p, false) {
                params.push(t.into());
            }
        }
        let ret = self.llvm_ty(&sig.ret);
        let fn_ty = match ret {
            Some(t) => t.fn_type(&params, false),
            None => self.cx.void_type().fn_type(&params, false),
        };
        // A consuming call destroys the record, unless the value does not own one.
        let consumed = if kind == FnKind::FnOnce {
            let drop = self.builder.build_extract_value(value, 2, "closure.drop").map_err(llvm_err)?;
            self.builder.build_is_not_null(drop.into_pointer_value(), "closure.owned").map_err(llvm_err)?
        } else {
            self.cx.bool_type().const_zero()
        };
        let mut values: Vec<BasicMetadataValueEnum<'ctx>> = vec![env.into(), consumed.into()];
        values.extend(args.iter().copied());
        if let Some(targets) = self.comparator_targets.get(sig.as_ref())
            && kind != FnKind::FnOnce
            && let Some(result_ty) = ret
        {
            let owner = self.current_fn();
            let join = self.cx.append_basic_block(owner, "compare.done");
            let mut incoming = Vec::with_capacity(targets.len() + 1);
            let actual =
                self.builder.build_ptr_to_int(code.into_pointer_value(), self.usize_ty, "").map_err(llvm_err)?;
            for target in targets {
                let body = self.closure_funcs[*target];
                let address = body.as_global_value().as_pointer_value().const_to_int(self.usize_ty);
                let is_target = self
                    .builder
                    .build_int_compare(inkwell::IntPredicate::EQ, actual, address, "known.compare")
                    .map_err(llvm_err)?;
                let direct = self.cx.append_basic_block(owner, "compare.direct");
                let next = self.cx.append_basic_block(owner, "compare.other");
                self.builder.build_conditional_branch(is_target, direct, next).map_err(llvm_err)?;
                self.builder.position_at_end(direct);
                let result = self.builder.build_call(body, &values, "").map_err(llvm_err)?;
                incoming.push((result.try_as_basic_value().basic().expect("comparator returns Ordering"), direct));
                self.builder.build_unconditional_branch(join).map_err(llvm_err)?;
                self.builder.position_at_end(next);
            }
            let fallback = self.builder.get_insert_block().expect("comparator has its fallback block");
            let result =
                self.builder.build_indirect_call(fn_ty, code.into_pointer_value(), &values, "").map_err(llvm_err)?;
            incoming.push((result.try_as_basic_value().basic().expect("comparator returns Ordering"), fallback));
            self.builder.build_unconditional_branch(join).map_err(llvm_err)?;
            self.builder.position_at_end(join);
            let phi = self.builder.build_phi(result_ty, "ordering").map_err(llvm_err)?;
            for (v, block) in &incoming {
                phi.add_incoming(&[(v, *block)]);
            }
            return Ok(Some(phi.as_basic_value()));
        }
        let call = self.builder.build_indirect_call(fn_ty, code.into_pointer_value(), &values, "").map_err(llvm_err)?;
        if ret.is_some() { Ok(call.try_as_basic_value().basic()) } else { Ok(None) }
    }

    /// Destroys a `Fn`/`FnMut` body's capture record when the call that entered the body consumed the value
    /// (an `FnOnce` call through a weakened type). The record is kept for ordinary `Fn`/`FnMut` calls.
    pub(super) fn destroy_if_consumed(
        &mut self,
        env: inkwell::values::PointerValue<'ctx>,
        drop: FunctionValue<'ctx>,
        consumed: IntValue<'ctx>,
    ) -> GenResult<()> {
        let current = self.current_fn();
        let destroy = self.cx.append_basic_block(current, "closure.consume");
        let after = self.cx.append_basic_block(current, "closure.keep");
        self.builder.build_conditional_branch(consumed, destroy, after).map_err(llvm_err)?;
        self.builder.position_at_end(destroy);
        self.builder.build_call(drop, &[env.into()], "").map_err(llvm_err)?;
        self.builder.build_unconditional_branch(after).map_err(llvm_err)?;
        self.builder.position_at_end(after);
        Ok(())
    }
}
