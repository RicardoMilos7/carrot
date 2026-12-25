//! `List<T>` and `Map<K, V>`: their layout, growth, indexing, and methods.
//!
//! Both have the three-word layout `{ ptr, len, cap }`, like a `String`. A list buffer holds `cap` elements of
//! `T`. A map buffer is an open-addressing hash table: `cap` slots (a power of two) of `(key, value, hash)` entries,
//! where a zero hash marks an empty slot and `len` counts the live entries. A key is placed at `hash & (cap - 1)`
//! and probes forward; a removal shifts the rest of its probe cluster back, so there are no tombstones. The table
//! grows (and rehashes) when the next insert would pass a 3/4 load factor. Iteration scans the slots, so its order
//! is unspecified, as the standard library says.

use super::{Codegen, GenResult, llvm_err};
use carrot_diag::Span;
use carrot_tir::{self as tir, Ty};
use inkwell::types::BasicType;
use inkwell::values::{BasicValueEnum, IntValue, PointerValue, StructValue};
use inkwell::{AddressSpace, IntPredicate};

/// The three words of a list or map, loaded from its place, and the allocator value it stores.
pub(super) struct Seq<'ctx> {
    addr: PointerValue<'ctx>,
    pub(super) data: PointerValue<'ctx>,
    pub(super) len: IntValue<'ctx>,
    pub(super) cap: IntValue<'ctx>,
    alloc: carrot_tir::Alloc,
    /// The address of the stored allocator value, when the container has one.
    alloc_addr: Option<PointerValue<'ctx>>,
}

impl<'ctx, 'a> Codegen<'ctx, 'a> {
    pub(super) fn ptr_ty(&self) -> inkwell::types::PointerType<'ctx> {
        self.cx.ptr_type(AddressSpace::default())
    }

    fn seq_field(
        &mut self,
        addr: PointerValue<'ctx>,
        alloc: &carrot_tir::Alloc,
        index: u32,
        name: &str,
    ) -> GenResult<PointerValue<'ctx>> {
        let ty = self.seq_ty(alloc);
        self.builder.build_struct_gep(ty, addr, index, name).map_err(llvm_err)
    }

    /// The `{ ptr, len, cap }` words of a list or map at `addr`, whose allocator the type names.
    pub(super) fn seq_load_at(&mut self, addr: PointerValue<'ctx>, alloc: &carrot_tir::Alloc) -> GenResult<Seq<'ctx>> {
        let ptr_ty = self.ptr_ty();
        let f0 = self.seq_field(addr, alloc, 0, "seq.ptr")?;
        let f1 = self.seq_field(addr, alloc, 1, "seq.len")?;
        let f2 = self.seq_field(addr, alloc, 2, "seq.cap")?;
        let data = self.builder.build_load(ptr_ty, f0, "").map_err(llvm_err)?.into_pointer_value();
        let len = self.builder.build_load(self.usize_ty, f1, "").map_err(llvm_err)?.into_int_value();
        let cap = self.builder.build_load(self.usize_ty, f2, "").map_err(llvm_err)?.into_int_value();
        let alloc_addr = match alloc.allocator_ty() {
            Some(_) => Some(self.seq_field(addr, alloc, 3, "seq.alloc")?),
            None => None,
        };
        Ok(Seq { addr, data, len, cap, alloc: alloc.clone(), alloc_addr })
    }

    pub(super) fn seq_store(&mut self, seq: &Seq<'ctx>) -> GenResult<()> {
        let f0 = self.seq_field(seq.addr, &seq.alloc, 0, "seq.ptr")?;
        let f1 = self.seq_field(seq.addr, &seq.alloc, 1, "seq.len")?;
        let f2 = self.seq_field(seq.addr, &seq.alloc, 2, "seq.cap")?;
        self.builder.build_store(f0, seq.data).map_err(llvm_err)?;
        self.builder.build_store(f1, seq.len).map_err(llvm_err)?;
        self.builder.build_store(f2, seq.cap).map_err(llvm_err)?;
        Ok(())
    }

    /// Bytes requested for a list buffer with storage (zero capacity means no allocation). Match
    /// `list_bytes(cap, T.size())` in std/src/list.ct: a zero-sized element takes no payload
    /// bytes, but a reserved list owns one byte, independent of capacity. Never use that byte
    /// as an element stride or include it in a payload copy.
    pub(super) fn list_buffer_bytes(&self, elem: &Ty, cap: IntValue<'ctx>) -> GenResult<IntValue<'ctx>> {
        let stride = self.layout_size(elem, false);
        if stride == 0 {
            Ok(self.usize_ty.const_int(1, false))
        } else {
            self.builder.build_int_mul(cap, self.usize_ty.const_int(stride, false), "list.bytes").map_err(llvm_err)
        }
    }

    fn usize_zero(&self) -> IntValue<'ctx> {
        self.usize_ty.const_zero()
    }

    /// The address of element `index` in a buffer of `elem` (no bounds check).
    pub(super) fn elem_ptr_at(
        &mut self,
        base: PointerValue<'ctx>,
        elem: &Ty,
        index: IntValue<'ctx>,
    ) -> Option<PointerValue<'ctx>> {
        let t = self.llvm_ty(elem)?;
        // SAFETY (LLVM): the caller checked `index < len`.
        unsafe { self.builder.build_in_bounds_gep(t, base, &[index], "elem") }.ok()
    }

    /// The address of element `index` in `seq` (no bounds check).
    fn elem_ptr(&mut self, seq: &Seq<'ctx>, elem: &Ty, index: IntValue<'ctx>) -> Option<PointerValue<'ctx>> {
        self.elem_ptr_at(seq.data, elem, index)
    }

    /// `Some(payload)` of an `Option<inner>`, or `None` when `payload` is `None`.
    pub(super) fn some_value(&mut self, inner: &Ty, payload: Option<BasicValueEnum<'ctx>>) -> StructValue<'ctx> {
        let ot = self.option_ty(inner);
        let yes = self.cx.bool_type().const_int(1, false);
        let agg = self
            .builder
            .build_insert_value(ot.const_zero(), yes, 0, "")
            .expect("inserting a tag into an Option")
            .into_struct_value();
        match (payload, self.llvm_ty(inner)) {
            (Some(p), Some(_)) => {
                self.builder.build_insert_value(agg, p, 1, "").expect("inserting a payload").into_struct_value()
            }
            _ => agg,
        }
    }

    /// `[T].to_list(): List<T>`: a new list holding a clone of every element of the slice. Allocates once for `len`
    /// elements and copies in bulk with `memcpy` when `T` is `Copy`.
    pub(super) fn slice_to_list(
        &mut self,
        args: &'a [tir::Expr],
        ty: &Ty,
        span: Span,
    ) -> GenResult<Option<BasicValueEnum<'ctx>>> {
        let Some((elem, alloc)) = self.list_info(ty) else { return Err("`to_list` returns a `List`".into()) };
        let elem = (*elem).clone();
        let (ptr, len) = self.view_parts(&args[0])?;
        let (ptr, len) = (ptr.into_pointer_value(), len.into_int_value());
        let seq_ty = self.seq_ty(&alloc);
        let slot = self.alloca(seq_ty.into(), "to_list")?;
        self.builder.build_store(slot, seq_ty.const_zero()).map_err(llvm_err)?;
        let elem_ty = self.llvm_ty(&elem);

        let alloc_bb = self.new_block("to_list.alloc");
        let end = self.new_block("to_list.end");
        let empty = self.builder.build_int_compare(IntPredicate::EQ, len, self.usize_zero(), "").map_err(llvm_err)?;
        self.builder.build_conditional_branch(empty, end, alloc_bb).map_err(llvm_err)?;

        self.builder.position_at_end(alloc_bb);
        let bytes = self.list_buffer_bytes(&elem, len)?;
        let align = self.value_align(&elem);
        let mut seq = self.seq_load_at(slot, &alloc)?;
        let buf = self.alloc_in(&alloc, seq.alloc_addr, bytes, align, Some(span))?;
        seq.data = buf;
        seq.len = len;
        seq.cap = len;
        self.seq_store(&seq)?;

        if self.is_copy(&elem) {
            if self.layout_size(&elem, false) != 0 {
                self.builder.build_memcpy(buf, 1, ptr, 1, bytes).map_err(llvm_err)?;
            }
            self.builder.build_unconditional_branch(end).map_err(llvm_err)?;
        } else {
            let index = self.alloca(self.usize_ty.into(), "to_list.i")?;
            self.builder.build_store(index, self.usize_ty.const_zero()).map_err(llvm_err)?;
            let header = self.new_block("to_list.cond");
            let body = self.new_block("to_list.body");
            self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
            self.builder.position_at_end(header);
            let i = self.builder.build_load(self.usize_ty, index, "").map_err(llvm_err)?.into_int_value();
            let go = self.builder.build_int_compare(IntPredicate::ULT, i, len, "").map_err(llvm_err)?;
            self.builder.build_conditional_branch(go, body, end).map_err(llvm_err)?;
            self.builder.position_at_end(body);
            if let Some(elem_t) = elem_ty {
                // SAFETY (LLVM): `i < len`.
                let src =
                    unsafe { self.builder.build_in_bounds_gep(elem_t, ptr, &[i], "to_list.src") }.map_err(llvm_err)?;
                let dst =
                    unsafe { self.builder.build_in_bounds_gep(elem_t, buf, &[i], "to_list.dst") }.map_err(llvm_err)?;
                self.clone_value(dst, src, &elem)?;
            }
            let next = self.builder.build_int_add(i, self.usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            self.builder.build_store(index, next).map_err(llvm_err)?;
            self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
        }

        self.builder.position_at_end(end);
        Ok(Some(self.builder.build_load(seq_ty, slot, "to_list.value").map_err(llvm_err)?))
    }

    /// A map entry is `(key, value, hash)`. A zero hash marks an empty slot; a live entry stores a nonzero hash.
    pub(super) fn map_entry_ty(key: &Ty, value: &Ty) -> Ty {
        Ty::Tuple(vec![key.clone(), value.clone(), Ty::Int(tir::IntTy::U64)])
    }

    fn map_entry_size(&self, key: &Ty, value: &Ty) -> u64 {
        self.layout_size(&Self::map_entry_ty(key, value), false)
    }

    /// A field of a map entry slot.
    fn map_field(
        &mut self,
        entry_t: inkwell::types::StructType<'ctx>,
        slot: PointerValue<'ctx>,
        index: u32,
        name: &str,
    ) -> GenResult<PointerValue<'ctx>> {
        self.builder.build_struct_gep(entry_t, slot, index, name).map_err(llvm_err)
    }

    /// The hash word of an entry slot; zero means empty.
    fn map_slot_hash(
        &mut self,
        entry_t: inkwell::types::StructType<'ctx>,
        slot: PointerValue<'ctx>,
    ) -> GenResult<IntValue<'ctx>> {
        let p = self.map_field(entry_t, slot, 2, "map.hash")?;
        Ok(self.builder.build_load(self.cx.i64_type(), p, "").map_err(llvm_err)?.into_int_value())
    }

    /// The address of slot `index` of a map.
    fn map_slot(&mut self, seq: &Seq<'ctx>, entry: &Ty, index: IntValue<'ctx>) -> GenResult<PointerValue<'ctx>> {
        self.elem_ptr(seq, entry, index).ok_or_else(|| "a map entry has no runtime type".to_string())
    }

    /// Drops every live entry of a map's slot table; the buffer itself is not freed.
    fn map_drop_entries(&mut self, seq: &Seq<'ctx>, key: &Ty, value: &Ty) -> GenResult<()> {
        if !self.needs_drop(key) && !self.needs_drop(value) {
            return Ok(());
        }
        let entry = Self::map_entry_ty(key, value);
        let entry_t = self.llvm_ty(&entry).expect("a map entry has a type").into_struct_type();
        let index = self.alloca(self.usize_ty.into(), "map.drop.i")?;
        self.builder.build_store(index, self.usize_ty.const_zero()).map_err(llvm_err)?;
        let header = self.new_block("map.drop.cond");
        let body = self.new_block("map.drop.body");
        let live = self.new_block("map.drop.live");
        let next = self.new_block("map.drop.next");
        let end = self.new_block("map.drop.end");
        self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
        self.builder.position_at_end(header);
        let i = self.builder.build_load(self.usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let more = self.builder.build_int_compare(IntPredicate::ULT, i, seq.cap, "").map_err(llvm_err)?;
        self.builder.build_conditional_branch(more, body, end).map_err(llvm_err)?;
        self.builder.position_at_end(body);
        let slot = self.map_slot(seq, &entry, i)?;
        let hash = self.map_slot_hash(entry_t, slot)?;
        let occupied = self
            .builder
            .build_int_compare(IntPredicate::NE, hash, self.cx.i64_type().const_zero(), "")
            .map_err(llvm_err)?;
        self.builder.build_conditional_branch(occupied, live, next).map_err(llvm_err)?;
        self.builder.position_at_end(live);
        let key_field = self.map_field(entry_t, slot, 0, "map.key")?;
        if self.needs_drop(key) {
            let glue = self.drop_glue(key);
            self.builder.build_call(glue, &[key_field.into()], "").map_err(llvm_err)?;
        }
        let value_field = self.map_field(entry_t, slot, 1, "map.value")?;
        if self.needs_drop(value) {
            let glue = self.drop_glue(value);
            self.builder.build_call(glue, &[value_field.into()], "").map_err(llvm_err)?;
        }
        self.builder.build_unconditional_branch(next).map_err(llvm_err)?;
        self.builder.position_at_end(next);
        let next_i = self.builder.build_int_add(i, self.usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.builder.build_store(index, next_i).map_err(llvm_err)?;
        self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
        self.builder.position_at_end(end);
        Ok(())
    }

    /// Drops a `ListIntoIter<T>`: the elements it has not handed out, then the buffer, through the allocator the
    /// iterator owns. Its layout is `{ ptr, len, cap, index, allocator? }`.
    pub(super) fn drop_list_into_iter(
        &mut self,
        addr: PointerValue<'ctx>,
        elem: &Ty,
        alloc: &carrot_tir::Alloc,
    ) -> GenResult<()> {
        let ptr_ty = self.ptr_ty();
        let seq_ty = self.iter_seq_ty_for(alloc);
        let field = |cg: &mut Self, i: u32, name: &str| -> GenResult<PointerValue<'ctx>> {
            cg.builder.build_struct_gep(seq_ty, addr, i, name).map_err(llvm_err)
        };
        let data = {
            let p = field(self, 0, "iter.ptr")?;
            self.builder.build_load(ptr_ty, p, "").map_err(llvm_err)?.into_pointer_value()
        };
        let len = {
            let p = field(self, 1, "iter.len")?;
            self.builder.build_load(self.usize_ty, p, "").map_err(llvm_err)?.into_int_value()
        };
        let cap = {
            let p = field(self, 2, "iter.cap")?;
            self.builder.build_load(self.usize_ty, p, "").map_err(llvm_err)?.into_int_value()
        };
        let index = {
            let p = field(self, 3, "iter.index")?;
            self.builder.build_load(self.usize_ty, p, "").map_err(llvm_err)?.into_int_value()
        };
        if self.needs_drop(elem) && self.llvm_ty(elem).is_some() {
            let elem = elem.clone();
            let elem_t = self.llvm_ty(&elem).expect("checked above");
            let i_slot = self.alloca(self.usize_ty.into(), "iter.drop.i")?;
            self.builder.build_store(i_slot, index).map_err(llvm_err)?;
            let header = self.new_block("iter.drop.cond");
            let body = self.new_block("iter.drop.body");
            let end = self.new_block("iter.drop.end");
            self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
            self.builder.position_at_end(header);
            let i = self.builder.build_load(self.usize_ty, i_slot, "").map_err(llvm_err)?.into_int_value();
            let go = self.builder.build_int_compare(IntPredicate::ULT, i, len, "").map_err(llvm_err)?;
            self.builder.build_conditional_branch(go, body, end).map_err(llvm_err)?;
            self.builder.position_at_end(body);
            // SAFETY (LLVM): index <= i < len.
            let p = unsafe { self.builder.build_in_bounds_gep(elem_t, data, &[i], "") }.map_err(llvm_err)?;
            let glue = self.drop_glue(&elem);
            self.builder.build_call(glue, &[p.into()], "").map_err(llvm_err)?;
            let next = self.builder.build_int_add(i, self.usize_ty.const_int(1, false), "").map_err(llvm_err)?;
            self.builder.build_store(i_slot, next).map_err(llvm_err)?;
            self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
            self.builder.position_at_end(end);
        }
        let alloc_addr = match alloc.allocator_ty() {
            Some(_) => Some(field(self, 4, "iter.alloc")?),
            None => None,
        };
        let bytes = self.list_buffer_bytes(elem, cap)?;
        let align = self.value_align(elem);
        self.dealloc_in(alloc, alloc_addr, data, bytes, align)?;
        self.drop_stored_allocator(alloc, alloc_addr)
    }

    /// The four-word layout of the list and map iterators without a stored allocator.
    pub(super) fn iter_seq_ty(&self) -> inkwell::types::StructType<'ctx> {
        let ptr = self.ptr_ty();
        self.cx.struct_type(&[ptr.into(), self.usize_ty.into(), self.usize_ty.into(), self.usize_ty.into()], false)
    }

    /// The layout of an `ArrayIntoIter<T, N>`: the array itself and the next index.
    pub(super) fn iter_array_ty(&self, elem: &Ty, n: u64) -> inkwell::types::StructType<'ctx> {
        let array = self.storage_ty(elem).array_type(n as u32);
        self.cx.struct_type(&[array.into(), self.usize_ty.into()], false)
    }

    /// Drops the allocator value stored at `addr`, after its buffer is released.
    pub(super) fn drop_stored_allocator(
        &mut self,
        alloc: &carrot_tir::Alloc,
        addr: Option<PointerValue<'ctx>>,
    ) -> GenResult<()> {
        if let (Some(ty), Some(addr)) = (alloc.allocator_ty(), addr)
            && self.needs_drop(ty)
        {
            self.drop_value(addr, ty)?;
        }
        Ok(())
    }

    /// Drops a map: every live entry, then the slot table, then the stored allocator.
    pub(super) fn drop_map(
        &mut self,
        addr: PointerValue<'ctx>,
        key: &Ty,
        value: &Ty,
        alloc: &carrot_tir::Alloc,
    ) -> GenResult<()> {
        let ptr_ty = self.ptr_ty();
        let seq_ty = self.seq_ty(alloc);
        let field = |cg: &mut Self, i: u32, name: &str| -> GenResult<PointerValue<'ctx>> {
            cg.builder.build_struct_gep(seq_ty, addr, i, name).map_err(llvm_err)
        };
        let data_field = field(self, 0, "map.ptr")?;
        let data = self.builder.build_load(ptr_ty, data_field, "").map_err(llvm_err)?.into_pointer_value();
        let len_field = field(self, 1, "map.len")?;
        let len = self.builder.build_load(self.usize_ty, len_field, "").map_err(llvm_err)?.into_int_value();
        let cap_field = field(self, 2, "map.cap")?;
        let cap = self.builder.build_load(self.usize_ty, cap_field, "").map_err(llvm_err)?.into_int_value();
        let alloc_addr = match alloc.allocator_ty() {
            Some(_) => Some(field(self, 3, "map.alloc")?),
            None => None,
        };
        let seq = Seq { addr, data, len, cap, alloc: alloc.clone(), alloc_addr };
        self.map_drop_entries(&seq, key, value)?;
        let size = self.usize_ty.const_int(self.map_entry_size(key, value), false);
        let bytes = self.builder.build_int_mul(cap, size, "").map_err(llvm_err)?;
        let align = self.value_align(&Self::map_entry_ty(key, value));
        self.dealloc_in(alloc, alloc_addr, data, bytes, align)?;
        self.drop_stored_allocator(alloc, alloc_addr)
    }

    /// Deep-copies a map: clones the allocator value first, then the live entries, and preserves the slot table's
    /// shape (and hashes).
    pub(super) fn clone_map(
        &mut self,
        dst: PointerValue<'ctx>,
        src: PointerValue<'ctx>,
        key: &Ty,
        value: &Ty,
        alloc: &carrot_tir::Alloc,
    ) -> GenResult<()> {
        let ptr_ty = self.ptr_ty();
        let entry = Self::map_entry_ty(key, value);
        let entry_t = self.llvm_ty(&entry).expect("a map entry has a type").into_struct_type();
        let seq_ty = self.seq_ty(alloc);
        let field_src = |cg: &mut Self, base: PointerValue<'ctx>, i: u32| -> GenResult<PointerValue<'ctx>> {
            cg.builder.build_struct_gep(seq_ty, base, i, "").map_err(llvm_err)
        };
        let src_ptr_field = field_src(self, src, 0)?;
        let src_len_field = field_src(self, src, 1)?;
        let src_cap_field = field_src(self, src, 2)?;
        let base = self.builder.build_load(ptr_ty, src_ptr_field, "").map_err(llvm_err)?.into_pointer_value();
        let len = self.builder.build_load(self.usize_ty, src_len_field, "").map_err(llvm_err)?.into_int_value();
        let cap = self.builder.build_load(self.usize_ty, src_cap_field, "").map_err(llvm_err)?.into_int_value();
        let mut dst_alloc_addr = None;
        if let Some(ty) = alloc.allocator_ty() {
            let s = field_src(self, src, 3)?;
            let d = field_src(self, dst, 3)?;
            self.clone_value(d, s, ty)?;
            dst_alloc_addr = Some(d);
        }
        // A map with no slots has no table (`std/src/map.ct`: `cap == 0` means a null `ptr`, and growing or consuming
        // the map frees only when `cap > 0`), so its clone allocates nothing either (issue #2099).
        let empty =
            self.builder.build_int_compare(IntPredicate::EQ, cap, self.usize_ty.const_zero(), "").map_err(llvm_err)?;
        let entry_block = self.builder.get_insert_block().expect("a clone is emitted inside a function");
        let allocate = self.new_block("map.clone.alloc");
        let done = self.new_block("map.clone.done");
        self.builder.build_conditional_branch(empty, done, allocate).map_err(llvm_err)?;
        self.builder.position_at_end(allocate);
        let bytes = self
            .builder
            .build_int_mul(cap, self.usize_ty.const_int(self.map_entry_size(key, value), false), "")
            .map_err(llvm_err)?;
        let align = self.value_align(&entry);
        let new_base = self.alloc_in(alloc, dst_alloc_addr, bytes, align, None)?;
        let index = self.alloca(self.usize_ty.into(), "map.clone.i")?;
        self.builder.build_store(index, self.usize_ty.const_zero()).map_err(llvm_err)?;
        let header = self.new_block("map.clone.cond");
        let body = self.new_block("map.clone.body");
        let live = self.new_block("map.clone.live");
        let next = self.new_block("map.clone.next");
        let end = self.new_block("map.clone.end");
        self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
        self.builder.position_at_end(header);
        let i = self.builder.build_load(self.usize_ty, index, "").map_err(llvm_err)?.into_int_value();
        let more = self.builder.build_int_compare(IntPredicate::ULT, i, cap, "").map_err(llvm_err)?;
        self.builder.build_conditional_branch(more, body, end).map_err(llvm_err)?;
        self.builder.position_at_end(body);
        let s = self.elem_ptr_at(base, &entry, i).ok_or_else(|| "a map entry has no runtime type".to_string())?;
        let d = self.elem_ptr_at(new_base, &entry, i).ok_or_else(|| "a map entry has no runtime type".to_string())?;
        let hash = self.map_slot_hash(entry_t, s)?;
        let d_hash = self.map_field(entry_t, d, 2, "map.hash")?;
        self.builder.build_store(d_hash, hash).map_err(llvm_err)?;
        let occupied = self
            .builder
            .build_int_compare(IntPredicate::NE, hash, self.cx.i64_type().const_zero(), "")
            .map_err(llvm_err)?;
        self.builder.build_conditional_branch(occupied, live, next).map_err(llvm_err)?;
        self.builder.position_at_end(live);
        let s_key = self.map_field(entry_t, s, 0, "map.key")?;
        let d_key = self.map_field(entry_t, d, 0, "map.key")?;
        let key_glue = self.clone_glue(key);
        self.builder.build_call(key_glue, &[d_key.into(), s_key.into()], "").map_err(llvm_err)?;
        let s_value = self.map_field(entry_t, s, 1, "map.value")?;
        let d_value = self.map_field(entry_t, d, 1, "map.value")?;
        let value_glue = self.clone_glue(value);
        self.builder.build_call(value_glue, &[d_value.into(), s_value.into()], "").map_err(llvm_err)?;
        self.builder.build_unconditional_branch(next).map_err(llvm_err)?;
        self.builder.position_at_end(next);
        let next_i = self.builder.build_int_add(i, self.usize_ty.const_int(1, false), "").map_err(llvm_err)?;
        self.builder.build_store(index, next_i).map_err(llvm_err)?;
        self.builder.build_unconditional_branch(header).map_err(llvm_err)?;
        self.builder.position_at_end(end);
        self.builder.build_unconditional_branch(done).map_err(llvm_err)?;
        self.builder.position_at_end(done);
        let table = self.builder.build_phi(ptr_ty, "map.clone.ptr").map_err(llvm_err)?;
        table.add_incoming(&[(&ptr_ty.const_null(), entry_block), (&new_base, end)]);
        let new_base = table.as_basic_value().into_pointer_value();
        let dst_ptr_field = field_src(self, dst, 0)?;
        let dst_len_field = field_src(self, dst, 1)?;
        let dst_cap_field = field_src(self, dst, 2)?;
        self.builder.build_store(dst_ptr_field, new_base).map_err(llvm_err)?;
        self.builder.build_store(dst_len_field, len).map_err(llvm_err)?;
        self.builder.build_store(dst_cap_field, cap).map_err(llvm_err)?;
        Ok(())
    }
}
