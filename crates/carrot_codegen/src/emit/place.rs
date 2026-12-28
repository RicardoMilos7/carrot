//! Places: assignment and the address of an lvalue.

use super::{Codegen, GenResult, Mode, llvm_err};
use carrot_tir::place::{constant_index, temp_projection_path};
use carrot_tir::{self as tir, IntTy, LocalKind, Ty};
use inkwell::AddressSpace;
use inkwell::module::Linkage;
use inkwell::values::{BasicValue, BasicValueEnum, PointerValue};

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    /// Reads a place expression in `mode`; a move leaves the place uninitialized and frees a `Heap` whose pointee
    /// was moved out (MV1, MV6), and a move out of a temporary projection records the moved path so the
    /// temporary's unmoved parts drop at statement end (DR5).
    pub(super) fn expr_place(&mut self, e: &'a tir::Expr, mode: Mode) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let moved_temp = if mode == Mode::Move && !self.is_copy(&e.ty) && self.place_path(e).is_none() {
            temp_projection_path(&self.defs(), e)
        } else {
            None
        };
        let root_moved = moved_temp.as_ref().map(|(root, path)| (*root as *const tir::Expr, path.as_slice()));
        // A `Copy` element or field of a `const` is read where the value lies in read-only data: the whole `const`
        // is not copied to the stack for it. Only reads come this way, so nothing can write to the data.
        let ptr = if self.is_copy(&e.ty)
            && let Some(id) = const_root(e)
            && let Some(data) = self.const_table(id)?
        {
            self.const_element_ptr(e, data)?
        } else {
            self.place_ptr_with(e, root_moved)?
        };
        let Some(ptr) = ptr else { return Ok(None) };
        let Some(t) = self.llvm_ty(&e.ty) else { return Ok(None) };
        let v = self.builder.build_load(t, ptr, "").map_err(llvm_err)?;
        v.as_instruction_value().expect("load instruction").set_alignment(1).map_err(|e| e.to_string())?;
        // A whole `*h` move leaves the `Heap`'s drop to free the allocation (MV6): the flag for the pointee says
        // it holds no value, so the drop skips it and frees the buffer exactly once.
        if mode == Mode::Move
            && !self.is_copy(&e.ty)
            && let Some((root, path)) = self.place_path(e)
        {
            self.mark_moved(root, &path);
        }
        Ok(Some(v))
    }

    /// The read-only global that holds the value of the `const` `id`, when it is plain data: scalars, text, and
    /// arrays, tuples, and structs of them.
    fn const_table(&mut self, id: usize) -> GenResult<Option<PointerValue<'ctx>>> {
        if let Some(known) = self.const_tables.get(&id) {
            return Ok(*known);
        }
        let program = self.program;
        let decl = &program.consts[id];
        let table = match self.constant_data(&decl.value)? {
            Some(value) => {
                let global = self.module.add_global(value.get_type(), None, &format!("const.{}", decl.name));
                global.set_initializer(&value);
                global.set_constant(true);
                global.set_linkage(Linkage::Private);
                Some(global.as_pointer_value())
            }
            None => None,
        };
        self.const_tables.insert(id, table);
        Ok(table)
    }

    /// `e` as an LLVM constant, built without emitting an instruction, or `None` when it is not literal data.
    fn constant_data(&mut self, e: &'a tir::Expr) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        use tir::ExprKind as K;
        let Some(t) = self.llvm_ty(&e.ty) else { return Ok(None) };
        let mut slots = Vec::new();
        match &e.kind {
            K::Bool(_) | K::Int(_) | K::Float(_) | K::Char(_) => return self.expr_mode(e, Mode::Use),
            K::Str(_) if e.ty == Ty::Str => return self.expr_mode(e, Mode::Use),
            K::Array(elems) if matches!(e.ty, Ty::Array(..)) => {
                for (i, elem) in elems.iter().enumerate() {
                    let Some(v) = self.constant_data(elem)? else { return Ok(None) };
                    slots.push((i as u32, v));
                }
            }
            K::ArrayRepeat(value, n) if *n <= 1 << 20 => {
                let Some(v) = self.constant_data(value)? else { return Ok(None) };
                slots.extend((0..*n as u32).map(|i| (i, v)));
            }
            K::Tuple(elems) => {
                for (i, elem) in elems.iter().enumerate() {
                    if self.llvm_ty(&elem.ty).is_none() {
                        continue;
                    }
                    let Some(v) = self.constant_data(elem)? else { return Ok(None) };
                    slots.push((i as u32, v));
                }
            }
            K::Struct(fields) => {
                let Ty::Struct(a) = &e.ty else { return Ok(None) };
                // A union or a packed struct is laid out by offsets, not as an LLVM struct of its fields.
                let decl = &self.program.structs[a.id];
                if decl.is_union || decl.packed.is_some() {
                    return Ok(None);
                }
                for (i, field) in fields {
                    if self.llvm_ty(&field.ty).is_none() {
                        continue;
                    }
                    let Some(v) = self.constant_data(field)? else { return Ok(None) };
                    slots.push((self.physical_index(&e.ty, *i), v));
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(self.build_aggregate(t, &slots)?))
    }

    /// The address of the element or field `e` inside the read-only global `data` of the `const` it reads.
    fn const_element_ptr(
        &mut self,
        e: &'a tir::Expr,
        data: PointerValue<'ctx>,
    ) -> GenResult<Option<PointerValue<'ctx>>> {
        match &e.kind {
            tir::ExprKind::Field(base, index) => {
                let ptr = self.const_element_ptr(base, data)?;
                let (Some(ptr), Some(t)) = (ptr, self.llvm_ty(&base.ty)) else { return Ok(None) };
                Ok(Some(self.c_field_ptr(t, ptr, &base.ty, *index)?))
            }
            tir::ExprKind::Index(base, index) => {
                let Ty::Array(_, len) = &base.ty else { return Ok(None) };
                let len = *len;
                let base_ptr = self.const_element_ptr(base, data)?;
                let i = self.expr_mode(index, Mode::Use)?;
                let i = self.need_int(i, &Ty::Int(IntTy::Usize));
                let bounded = super::proof::value(index).is_some_and(|r| r.below(i128::from(len)));
                if !bounded && !self.index_in_bounds(base, index) {
                    self.bounds_check(i, self.usize_ty.const_int(len, false), e.span)?;
                }
                let (Some(base_ptr), Some(array_t)) = (base_ptr, self.llvm_ty(&base.ty)) else { return Ok(None) };
                let zero = self.usize_ty.const_int(0, false);
                // SAFETY (LLVM): the index was checked against the array length above.
                let ptr =
                    unsafe { self.builder.build_in_bounds_gep(array_t, base_ptr, &[zero, i], "") }.map_err(llvm_err)?;
                Ok(Some(ptr))
            }
            _ => Ok(Some(data)),
        }
    }

    /// `place = value`: evaluates the value (by the caller), drops the old value (DR4), stores, and marks the place
    /// initialized again. A place behind an index or a `Heap` dereference is not tracked (neither is a place), so
    /// its old value is dropped through its address and no drop flag is touched.
    pub(super) fn assign(
        &mut self,
        place: &'a tir::Expr,
        v: Option<BasicValueEnum<'ctx>>,
        held: Option<PointerValue<'ctx>>,
    ) -> GenResult<()> {
        let Some(ptr) = self.place_ptr(place)? else { return Ok(()) };
        self.release_arguments(held.into_iter().collect())?;
        self.assign_at(place, ptr, v)
    }

    /// The store of [`Self::assign`] to `ptr`, the place's address computed already.
    fn assign_at(
        &mut self,
        place: &'a tir::Expr,
        ptr: PointerValue<'ctx>,
        v: Option<BasicValueEnum<'ctx>>,
    ) -> GenResult<()> {
        let Some(_t) = self.llvm_ty(&place.ty) else { return Ok(()) };
        let root = self.place_path(place);
        let crossing = !is_tracked_place(&self.defs(), place);
        // Only the static initializer stores a value with a destructor in a static: an atomic (`spec/globals.md`,
        // GL2). Nothing was there before it.
        let first_store = matches!(place.kind, tir::ExprKind::Static(_)) && self.needs_drop(&place.ty);
        if !first_store && self.needs_drop(&place.ty) {
            match (&root, crossing) {
                (_, true) | (None, false) => self.drop_value(ptr, &place.ty)?,
                (Some((id, path)), false) => self.drop_at(*id, path, &place.ty)?,
            }
        }
        let v = self.need(v, &place.ty);
        self.builder.build_store(ptr, v).map_err(llvm_err)?.set_alignment(1).map_err(|e| e.to_string())?;
        if !crossing && let Some((id, path)) = &root {
            self.set_initialized(*id, path);
        }
        if first_store {
            self.own_atomic_cells(ptr, &place.ty)?;
        }
        Ok(())
    }

    /// Moves the cells of the atomics in the static at `ptr` from the heap into globals of the program. A static is
    /// never dropped (GL5), so a heap cell would be lost each time a shared library is unloaded; a global goes with
    /// the library's own data. This runs in the static initializer, before any other code can see the cells.
    fn own_atomic_cells(&mut self, ptr: PointerValue<'ctx>, ty: &Ty) -> GenResult<()> {
        let (Some(t), true) = (self.llvm_ty(ty), self.needs_drop(ty)) else { return Ok(()) };
        match ty {
            Ty::Struct(a) if self.program.structs[a.id].is_atomic_scalar() => {
                let at = self.c_field_ptr(t, ptr, ty, 0)?;
                let Ty::CPtr(value_ty) = self.program.structs[a.id].fields[0].ty.clone() else {
                    return Err("an atomic does not hold a pointer to its cell".into());
                };
                let Some(value_ty) = self.llvm_ty(&value_ty) else { return Ok(()) };
                let cell = self.builder.build_load(self.ptr_ty(), at, "cell").map_err(llvm_err)?;
                let start = self.builder.build_load(value_ty, cell.into_pointer_value(), "start").map_err(llvm_err)?;
                let owned = self.module.add_global(value_ty, None, "carrot.static_cell");
                owned.set_initializer(&value_ty.const_zero());
                owned.set_linkage(Linkage::Internal);
                owned.set_alignment(8);
                self.builder.build_store(owned.as_pointer_value(), start).map_err(llvm_err)?;
                self.builder.build_store(at, owned.as_pointer_value()).map_err(llvm_err)?;
                self.builder.build_call(self.rt.free, &[cell.into()], "").map_err(llvm_err)?;
            }
            Ty::Struct(a) => {
                let fields: Vec<Ty> = self.program.structs[a.id].fields.iter().map(|f| f.ty.clone()).collect();
                for (i, field) in fields.iter().enumerate() {
                    let at = self.c_field_ptr(t, ptr, ty, i)?;
                    self.own_atomic_cells(at, field)?;
                }
            }
            Ty::Tuple(fields) => {
                for (i, field) in fields.iter().enumerate() {
                    let at = self.c_field_ptr(t, ptr, ty, i)?;
                    self.own_atomic_cells(at, field)?;
                }
            }
            Ty::Array(element, len) => {
                for i in 0..*len {
                    let index = [self.usize_ty.const_zero(), self.usize_ty.const_int(i, false)];
                    // SAFETY (LLVM): `i` is below the array's length.
                    let at = unsafe { self.builder.build_in_bounds_gep(t, ptr, &index, "").map_err(llvm_err)? };
                    self.own_atomic_cells(at, element)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `place op= value` on a built-in type or a raw C pointer (`spec/compound-assignment.md`, CA2, CA3). The value is
    /// evaluated first, then the place's address once; the place is read, the operator applied with the binary
    /// operator's rules, and the result stored. A built-in place has no drop, so no drop flag is touched.
    pub(super) fn compound_assign(
        &mut self,
        op: tir::BinOp,
        place: &'a tir::Expr,
        value: &'a tir::Expr,
        span: carrot_diag::Span,
    ) -> GenResult<()> {
        let v = self.expr_mode(value, Mode::Use)?;
        let Some(ptr) = self.place_ptr(place)? else { return Ok(()) };
        let Some(t) = self.llvm_ty(&place.ty) else { return Ok(()) };
        let old = self.builder.build_load(t, ptr, "").map_err(llvm_err)?;
        old.as_instruction_value().unwrap().set_alignment(1).map_err(|e| e.to_string())?;
        let new = if let Ty::CPtr(_) = place.ty {
            self.pointer_offset(op, Some(old), v, &place.ty, &value.ty)?
        } else {
            self.arith_values(op, &place.ty, Some(old), v, &value.ty, span)?
        };
        let Some(new) = new else { return Ok(()) };
        self.builder.build_store(ptr, new).map_err(llvm_err)?.set_alignment(1).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// `place op= value` on a user type (`spec/compound-assignment.md`, CA5), in the order of CA2: the value is
    /// evaluated first, then the place's address once. That address is the operator's first operand and, after the
    /// call, where the result is stored (the old value is dropped first, DR4). `call` is `Call(f, [place, value])`.
    pub(super) fn op_assign(&mut self, place: &'a tir::Expr, call: &'a tir::Expr) -> GenResult<()> {
        let tir::ExprKind::Call(f, args, _) = &call.kind else {
            let v = self.expr_mode(call, Mode::Move)?;
            return self.assign(place, v, None);
        };
        let program = self.program;
        let callee = &program.functions[f.0];
        let mut evaluated = vec![None; args.len()];
        let mut held = Vec::new();
        for (i, arg) in args.iter().enumerate().skip(1) {
            evaluated[i] = self.call_arg(callee, i, arg)?;
            if owns_param(callee, i) && super::expr::may_leave(place) {
                held.extend(self.hold_argument(evaluated[i], &arg.ty)?);
            }
        }
        let ptr = self.place_ptr(place)?;
        self.release_arguments(held)?;
        if let Some(p) = callee.params.first() {
            let local = &callee.locals[p.0];
            evaluated[0] = if local.by_ref || local.ref_param {
                // A by-value receiver is a copy of the place, as any by-value argument is.
                let ptr = match ptr {
                    Some(ptr) if local.by_ref && local.kind == LocalKind::OwnParam => {
                        Some(self.copy_of(ptr, &place.ty)?)
                    }
                    ptr => ptr,
                };
                Some(ptr.unwrap_or_else(|| self.cx.ptr_type(AddressSpace::default()).get_undef()).into())
            } else {
                // The operator interfaces borrow `self` (OP8); a by-value receiver reads the place's value.
                match (ptr, self.llvm_ty(&local.ty)) {
                    (Some(ptr), Some(t)) => Some(self.builder.build_load(t, ptr, "").map_err(llvm_err)?),
                    _ => None,
                }
            };
        }
        let v = self.finish_call(*f, evaluated, &call.ty)?;
        match ptr {
            Some(ptr) => self.assign_at(place, ptr, v),
            None => Ok(()),
        }
    }

    /// Whether `index` is a loop variable known to stay in `0..base.len()` while the current loop body runs.
    fn index_in_bounds(&self, base: &tir::Expr, index: &tir::Expr) -> bool {
        let (tir::ExprKind::Local(index), tir::ExprKind::Local(collection)) = (&index.kind, &base.kind) else {
            return false;
        };
        self.bounds_facts.iter().any(|(i, c)| i == index && c == collection)
    }

    /// Declares one LLVM global for each `static` and `static mut` (`spec/globals.md`, GL1). The static initializer
    /// stores each value before `main` runs, so every global starts zeroed.
    pub(super) fn declare_statics(&mut self) {
        let program = self.program;
        self.statics = vec![None; program.consts.len()];
        for (i, c) in program.consts.iter().enumerate() {
            if c.kind == tir::ConstKind::Const {
                continue;
            }
            let Some(t) = self.llvm_ty(&c.value.ty) else { continue };
            let global = self.module.add_global(t, None, &format!("carrot.static.{}", c.name));
            global.set_initializer(&t.const_zero());
            global.set_linkage(Linkage::Internal);
            self.link_library_static(i, global);
            self.statics[i] = Some(global.as_pointer_value());
        }
    }

    /// The address of a place expression that starts at a local, without spilling anything.
    pub(super) fn direct_place_ptr(&mut self, e: &'a tir::Expr) -> GenResult<Option<PointerValue<'ctx>>> {
        if self.place_path(e).is_none() {
            return Ok(None);
        }
        self.place_ptr(e)
    }

    /// The address of a place expression (a local or an element of one). Other expressions are evaluated into a
    /// temporary slot. `None` for values without storage.
    pub(super) fn place_ptr(&mut self, e: &'a tir::Expr) -> GenResult<Option<PointerValue<'ctx>>> {
        self.place_ptr_with(e, None)
    }

    fn place_ptr_with(
        &mut self,
        e: &'a tir::Expr,
        moved_temp: Option<(*const tir::Expr, &[usize])>,
    ) -> GenResult<Option<PointerValue<'ctx>>> {
        match &e.kind {
            tir::ExprKind::Local(id) => Ok(self.slots[id.0]),
            tir::ExprKind::Static(id) => Ok(self.statics[id.0]),
            tir::ExprKind::Field(base, index) => {
                let base_ptr = self.place_ptr_with(base, moved_temp)?;
                let (Some(ptr), Some(t)) = (base_ptr, self.llvm_ty(&base.ty)) else { return Ok(None) };
                let field = self.c_field_ptr(t, ptr, &base.ty, *index)?;
                Ok(Some(field))
            }
            tir::ExprKind::Index(base, index) => match &base.ty {
                Ty::Array(_, len) => {
                    let len = *len;
                    let base_ptr = self.place_ptr_with(base, moved_temp)?;
                    let i = self.expr_mode(index, Mode::Use)?;
                    let i = self.need_int(i, &Ty::Int(IntTy::Usize));
                    // A constant index in range needs no check, and neither does a loop index from
                    // `for i in 0..xs.len()` (issue #428).
                    let bounded = super::proof::value(index).is_some_and(|r| r.below(i128::from(len)));
                    if !bounded && !self.index_in_bounds(base, index) {
                        self.bounds_check(i, self.usize_ty.const_int(len, false), e.span)?;
                    }
                    let (Some(base_ptr), Some(array_t)) = (base_ptr, self.llvm_ty(&base.ty)) else {
                        return Ok(None);
                    };
                    let zero = self.usize_ty.const_int(0, false);
                    // SAFETY (LLVM): the index was checked against the array length above.
                    let ptr = unsafe { self.builder.build_in_bounds_gep(array_t, base_ptr, &[zero, i], "") }
                        .map_err(llvm_err)?;
                    Ok(Some(ptr))
                }
                Ty::Slice(elem) => {
                    let elem = (**elem).clone();
                    let v = self.expr_mode(base, Mode::Use)?;
                    if self.llvm_ty(&base.ty).is_none() {
                        self.expr_mode(index, Mode::Use)?;
                        return Ok(None);
                    }
                    let s = self.need(v, &base.ty).into_struct_value();
                    let ptr =
                        self.builder.build_extract_value(s, 0, "slice.ptr").map_err(llvm_err)?.into_pointer_value();
                    let len = self.builder.build_extract_value(s, 1, "slice.len").map_err(llvm_err)?.into_int_value();
                    let i = self.expr_mode(index, Mode::Use)?;
                    let i = self.need_int(i, &Ty::Int(IntTy::Usize));
                    if !self.index_in_bounds(base, index) {
                        self.bounds_check(i, len, e.span)?;
                    }
                    match self.llvm_ty(&elem) {
                        Some(elem_t) => {
                            // SAFETY (LLVM): the index is in bounds by the check above, or by the elided one.
                            let ptr =
                                unsafe { self.builder.build_in_bounds_gep(elem_t, ptr, &[i], "") }.map_err(llvm_err)?;
                            Ok(Some(ptr))
                        }
                        None => Ok(None),
                    }
                }
                _ if self.list_info(&base.ty).is_some() => {
                    let (elem, _) = self.list_info(&base.ty).expect("checked by the guard");
                    let elem = (*elem).clone();
                    let base_ptr = self.place_ptr_with(base, moved_temp)?;
                    let i = self.expr_mode(index, Mode::Use)?;
                    let i = self.need_int(i, &Ty::Int(IntTy::Usize));
                    let Some(base_ptr) = base_ptr else {
                        return Ok(None);
                    };
                    let data_field =
                        self.builder.build_struct_gep(self.string_ty, base_ptr, 0, "list.ptr").map_err(llvm_err)?;
                    let len_field =
                        self.builder.build_struct_gep(self.string_ty, base_ptr, 1, "list.len").map_err(llvm_err)?;
                    let ptr_ty = self.cx.ptr_type(inkwell::AddressSpace::default());
                    let data = self.builder.build_load(ptr_ty, data_field, "").map_err(llvm_err)?.into_pointer_value();
                    let len = self.builder.build_load(self.usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
                    if !self.index_in_bounds(base, index) {
                        self.bounds_check(i, len, e.span)?;
                    }
                    match self.llvm_ty(&elem) {
                        Some(elem_t) => {
                            // SAFETY (LLVM): the index is in bounds by the check above, or by the elided one.
                            let p = unsafe { self.builder.build_in_bounds_gep(elem_t, data, &[i], "") }
                                .map_err(llvm_err)?;
                            Ok(Some(p))
                        }
                        None => Ok(None),
                    }
                }
                _ => {
                    // The base diverged; this code is unreachable.
                    self.expr_mode(base, Mode::Use)?;
                    self.expr_mode(index, Mode::Use)?;
                    Ok(None)
                }
            },
            tir::ExprKind::DerefRef(base) => {
                let v = self.expr_mode(base, Mode::Use)?;
                match v {
                    Some(v) => Ok(Some(v.into_pointer_value())),
                    None => Ok(None),
                }
            }
            tir::ExprKind::Deref(base) => {
                let Some(storage) = self.place_ptr_with(base, moved_temp)? else { return Ok(None) };
                let ptr_slot = match &base.ty {
                    Ty::Heap(_, alloc) if alloc.allocator_ty().is_some() => {
                        let heap_ty = self.heap_ty(alloc).into_struct_type();
                        self.builder.build_struct_gep(heap_ty, storage, 0, "heap.ptr").map_err(llvm_err)?
                    }
                    _ => storage,
                };
                let p = self.builder.build_load(self.ptr_ty(), ptr_slot, "heap").map_err(llvm_err)?;
                Ok(Some(p.into_pointer_value()))
            }
            // A view of a place in an `any`: spilled so the callee can borrow it, but never dropped (AN3).
            tir::ExprKind::AnyView { place, vtable, .. } => {
                let view = self.any_view(place, *vtable)?;
                let slot = self.alloca(self.any_ty.into(), "any.view")?;
                self.builder.build_store(slot, view).map_err(llvm_err)?;
                Ok(Some(slot))
            }
            tir::ExprKind::PtrDeref(base) => {
                let Some(v) = self.expr_mode(base, Mode::Use)? else { return Ok(None) };
                let ptr = v.into_pointer_value();
                if self.undefined_checks {
                    self.check_raw_pointer(ptr, &e.ty, e.span)?;
                }
                Ok(Some(ptr))
            }
            _ => {
                let v = self.expr_mode(e, Mode::Use)?;
                match self.llvm_ty(&e.ty) {
                    Some(t) => {
                        let slot = self.alloca(t, "tmp")?;
                        let v = self.need(v, &e.ty);
                        self.builder.build_store(slot, v).map_err(llvm_err)?;
                        let moved = match moved_temp {
                            Some((root, path)) if std::ptr::eq(e, root) => vec![path.to_vec()],
                            _ => Vec::new(),
                        };
                        // The value is a temporary of the statement that contains this expression (DR5).
                        self.add_temp_slot_moved(slot, &e.ty, moved);
                        Ok(Some(slot))
                    }
                    None => Ok(None),
                }
            }
        }
    }
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    /// `--sanitize=undefined`: a `CPtr` about to be dereferenced must be non-null and aligned for the type it points
    /// at, or the program panics at the dereference (`spec/sanitizers.md`, SAN4). Both are undefined behavior in
    /// the LLVM IR a dereference becomes, so the check is the only place they can be reported.
    fn check_raw_pointer(&mut self, ptr: PointerValue<'ctx>, pointee: &Ty, span: carrot_diag::Span) -> GenResult<()> {
        let null = self.builder.build_is_not_null(ptr, "").map_err(llvm_err)?;
        self.check(null, "null pointer dereference", span)?;
        let align = self.llvm_ty(pointee).map_or(1, |t| u64::from(self.target_data.get_abi_alignment(&t)));
        if align > 1 {
            let address = self.builder.build_ptr_to_int(ptr, self.usize_ty, "").map_err(llvm_err)?;
            let mask = self.usize_ty.const_int(align - 1, false);
            let low = self.builder.build_and(address, mask, "").map_err(llvm_err)?;
            let aligned = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, low, self.usize_ty.const_zero(), "")
                .map_err(llvm_err)?;
            self.check(
                aligned,
                &format!("misaligned pointer dereference: `{pointee}` needs {align}-byte alignment"),
                span,
            )?;
        }
        Ok(())
    }
}

/// Whether `callee` takes over argument `i`: an owned parameter, passed by value.
pub(super) fn owns_param(callee: &tir::Function, i: usize) -> bool {
    callee.params.get(i).is_some_and(|p| {
        let local = &callee.locals[p.0];
        !local.by_ref && !local.ref_param && local.kind == LocalKind::OwnParam
    })
}

/// A local, possibly followed by fields, indexing, and dereferences: its storage outlives the current statement.
/// A reference dereference is always a place, even when the reference came from a call (a user `Index`
/// implementation returns one, `spec/operators.md` OP9): the referent belongs to someone else's storage, so
/// reading it must not record a temporary drop.
pub(super) fn is_place(e: &tir::Expr) -> bool {
    match &e.kind {
        tir::ExprKind::Local(_) | tir::ExprKind::DerefRef(_) | tir::ExprKind::PtrDeref(_) => true,
        tir::ExprKind::Field(base, _) | tir::ExprKind::Index(base, _) | tir::ExprKind::Deref(base) => is_place(base),
        _ => false,
    }
}

/// An expression whose `Mode::Use` evaluation reads storage without transferring ownership: either a place that
/// outlives the statement (`is_place`), a `static`, or a projection whose temporary base `place_ptr` already
/// registered in `self.temps`.
pub(super) fn is_lvalue(e: &tir::Expr) -> bool {
    matches!(
        e.kind,
        tir::ExprKind::Local(_)
            | tir::ExprKind::Static(_)
            | tir::ExprKind::Field(..)
            | tir::ExprKind::Index(..)
            | tir::ExprKind::Deref(..)
            | tir::ExprKind::PtrDeref(_)
            | tir::ExprKind::DerefRef(_)
    )
}

/// A place whose path the drop flags follow: a local, its fields, constant array and `List` indices, and the
/// fields of a `Heap` pointee.
pub(super) fn is_tracked_place(defs: &carrot_tir::TypeDefs, e: &tir::Expr) -> bool {
    match &e.kind {
        tir::ExprKind::Local(_) => true,
        tir::ExprKind::Field(base, _) => is_tracked_place(defs, base),
        tir::ExprKind::Index(base, index) => {
            is_tracked_place(defs, base)
                && (matches!(base.ty, Ty::Array(..)) || defs.list_parts(&base.ty).is_some())
                && constant_index(index).is_some()
        }
        tir::ExprKind::Deref(base) => is_tracked_place(defs, base) && matches!(base.ty, Ty::Heap(_, _)),
        _ => false,
    }
}

/// The `const` whose element or field `e` reads, through array indexes and fields only.
fn const_root(e: &tir::Expr) -> Option<usize> {
    fn walk(e: &tir::Expr) -> Option<usize> {
        match &e.kind {
            tir::ExprKind::Const(id) => Some(id.0),
            tir::ExprKind::Field(base, _) => walk(base),
            tir::ExprKind::Index(base, _) if matches!(base.ty, Ty::Array(..)) => walk(base),
            _ => None,
        }
    }
    matches!(e.kind, tir::ExprKind::Index(..) | tir::ExprKind::Field(..)).then(|| walk(e)).flatten()
}
