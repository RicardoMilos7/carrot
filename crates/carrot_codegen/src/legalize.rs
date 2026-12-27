//! Large aggregates live in memory (issue #1156).
//!
//! Code generation treats arrays, tuples, and structs as SSA values: it loads a whole value, builds one with
//! `insertvalue`, stores it whole, and passes and returns it directly. LLVM's instruction selection splits such a
//! value into one node per element and fails at 65536 of them (a `[u8; 65536]`). It is slow long before that: with
//! enums of 33 to 325 words, selecting and allocating registers took four fifths of a large program's build, and gave
//! code eight times the size (issue #2139). This pass runs on the finished module and moves every large aggregate
//! value into memory, as clang does for C:
//!
//! 1. A Carrot function that returns a large aggregate gets a leading pointer parameter it stores the result
//!    through, and a large by-value parameter becomes a pointer to a copy the caller makes; every call changes to
//!    match. Exported functions and C declarations keep their C signatures. Where the address of one is taken, an
//!    internal wrapper with the Carrot signature stands in for it, so every function pointer the program calls
//!    through has the Carrot signature.
//! 2. Every instruction that produces a large aggregate (`load`, `insertvalue`, `extractvalue`, `phi`, `select`,
//!    `freeze`) gets a stack slot and writes its value there with `memcpy`, and its uses read the slot: a `store`
//!    becomes a `memcpy`, and an `extractvalue` a load of the one element. A stored large constant is copied from a
//!    private global, or zeroed with `memset`.
//!
//! The slots of step 2 are many: each value has one. LLVM gives each its own place in the frame, so a build that does
//! not optimize lets values share a slot when none lives across a block and no two live at once.
//!
//! A smaller aggregate stays a value, but a `load` whose only use is the `store` right after it is a copy of memory
//! and becomes a `memmove` from [`COPIED_AGGREGATE_LEAVES`] scalars on. Without optimization every such value would
//! otherwise be spilled to a stack area of its own.
//!
//! Step 1 introduces only whole-value loads and stores, which step 2 then turns into copies. A value no step can
//! move (the result of a C function returning a large aggregate by value) is left as it was.

use std::collections::{HashMap, HashSet};

use inkwell::llvm_sys::core::*;
use inkwell::llvm_sys::debuginfo::{LLVMGetSubprogram, LLVMInstructionGetDebugLoc, LLVMSetSubprogram};
use inkwell::llvm_sys::prelude::*;
use inkwell::llvm_sys::target::{
    LLVMABIAlignmentOfType, LLVMGetModuleDataLayout, LLVMIntPtrTypeInContext, LLVMStoreSizeOfType, LLVMTargetDataRef,
};
use inkwell::llvm_sys::{LLVMAttributeFunctionIndex, LLVMAttributeReturnIndex, LLVMLinkage, LLVMOpcode, LLVMTypeKind};
use inkwell::module::Module;

/// The number of scalar leaves from which an array or struct is kept in memory rather than as an SSA value. It is part
/// of the calling convention (step 1), which a program and the archives it links share. A 4x4 matrix stays a value.
const LARGE_AGGREGATE_LEAVES: u64 = 32;

/// The number of scalar leaves from which a `load` and the `store` after it are one copy of memory.
const COPIED_AGGREGATE_LEAVES: u64 = 16;

/// Moves every large aggregate value in `module` into memory (see the module documentation). `c_abi` names the
/// functions that keep their C signature: the exported ones and the C declarations. `carrot` names the Carrot
/// functions of the program, including those another codegen unit defines, whose declarations take the same Carrot
/// signature as their definitions (`partition.rs`). `share` lets values that do not live at once share a slot: an
/// optimized build wants a slot for each value, which its passes then remove.
pub(crate) fn legalize_large_aggregates(
    module: &Module<'_>,
    c_abi: &HashSet<String>,
    carrot: &HashSet<String>,
    share: bool,
) {
    // SAFETY: the module is valid and owned by the caller for the whole pass, and every reference the pass creates
    // or reads belongs to it and its context.
    unsafe {
        let mut pass = Pass::new(module.as_mut_ptr());
        pass.signatures(c_abi, carrot);
        for f in functions(pass.module) {
            if LLVMCountBasicBlocks(f) > 0 {
                pass.demote(f);
                pass.copies(f);
                if share {
                    pass.share_slots(f);
                }
            }
        }
    }
}

struct Pass {
    module: LLVMModuleRef,
    cx: LLVMContextRef,
    target: LLVMTargetDataRef,
    builder: LLVMBuilderRef,
    /// The type of `memcpy` and `memset` lengths.
    size_ty: LLVMTypeRef,
    i32_ty: LLVMTypeRef,
    ptr_ty: LLVMTypeRef,
    leaves: HashMap<LLVMTypeRef, u64>,
    /// The private global holding each large constant that is copied.
    constants: HashMap<LLVMValueRef, LLVMValueRef>,
    /// The stack slot (or reused source pointer) of each large value of the function being demoted.
    homes: HashMap<LLVMValueRef, Home>,
    /// The slots that hold one value each, by function: written where the value is made, and then only read.
    slots: HashMap<LLVMValueRef, Vec<LLVMValueRef>>,
    /// The slots calls return a large result through.
    results: HashSet<LLVMValueRef>,
}

#[derive(Clone, Copy)]
struct Home {
    ptr: LLVMValueRef,
    align: u32,
    /// True when `ptr` is a fresh `alloca` owned by this value, so it cannot alias any other pointer.
    fresh: bool,
}

impl Drop for Pass {
    fn drop(&mut self) {
        // SAFETY: the builder was created by `Pass::new` and is disposed of once.
        unsafe { LLVMDisposeBuilder(self.builder) }
    }
}

impl Pass {
    unsafe fn new(module: LLVMModuleRef) -> Pass {
        unsafe {
            let cx = LLVMGetModuleContext(module);
            let target = LLVMGetModuleDataLayout(module);
            Pass {
                module,
                cx,
                target,
                builder: LLVMCreateBuilderInContext(cx),
                size_ty: LLVMIntPtrTypeInContext(cx, target),
                i32_ty: LLVMInt32TypeInContext(cx),
                ptr_ty: LLVMPointerTypeInContext(cx, 0),
                leaves: HashMap::new(),
                constants: HashMap::new(),
                homes: HashMap::new(),
                slots: HashMap::new(),
                results: HashSet::new(),
            }
        }
    }

    // --- Step 1: signatures --------------------------------------------------------------------------------------

    unsafe fn signatures(&mut self, c_abi: &HashSet<String>, carrot: &HashSet<String>) {
        unsafe {
            let mut c_functions = HashSet::new();
            for f in functions(self.module) {
                let name = value_name(f);
                if name.starts_with("llvm.") || !self.signature_is_large(LLVMGlobalGetValueType(f)) {
                    continue;
                }
                if LLVMCountBasicBlocks(f) > 0 {
                    if c_abi.contains(&name) {
                        c_functions.insert(f);
                    } else {
                        self.rewrite_function(f);
                    }
                } else if carrot.contains(&name) && !c_abi.contains(&name) {
                    // Another codegen unit defines this Carrot function; its declaration must take the same
                    // rewritten signature as that definition (`partition.rs`).
                    self.rewrite_declaration(f);
                } else {
                    c_functions.insert(f);
                }
            }
            for &g in &c_functions {
                self.wrap_address_uses(g);
            }
            let mut calls = Vec::new();
            for f in functions(self.module) {
                for inst in function_instructions(f) {
                    if LLVMGetInstructionOpcode(inst) != LLVMOpcode::LLVMCall {
                        continue;
                    }
                    let callee = LLVMGetCalledValue(inst);
                    if c_functions.contains(&callee) || !LLVMIsAInlineAsm(callee).is_null() {
                        continue;
                    }
                    if self.signature_is_large(LLVMGetCalledFunctionType(inst)) {
                        calls.push(inst);
                    }
                }
            }
            for call in calls {
                self.rewrite_call(call);
            }
        }
    }

    unsafe fn signature_is_large(&mut self, fn_ty: LLVMTypeRef) -> bool {
        unsafe { self.is_large(LLVMGetReturnType(fn_ty)) || param_types(fn_ty).into_iter().any(|t| self.is_large(t)) }
    }

    /// The Carrot signature of `fn_ty`: a large result is returned through a leading pointer, and a large parameter
    /// is passed by address. Also whether the result is large, and which parameters are.
    unsafe fn carrot_signature(&mut self, fn_ty: LLVMTypeRef) -> (LLVMTypeRef, bool, Vec<bool>) {
        unsafe {
            let ret = LLVMGetReturnType(fn_ty);
            let ret_large = self.is_large(ret);
            let params = param_types(fn_ty);
            let large: Vec<bool> = params.iter().map(|&t| self.is_large(t)).collect();
            let mut new_params: Vec<LLVMTypeRef> = Vec::new();
            if ret_large {
                new_params.push(self.ptr_ty);
            }
            for (&t, &l) in params.iter().zip(&large) {
                new_params.push(if l { self.ptr_ty } else { t });
            }
            let new_ret = if ret_large { LLVMVoidTypeInContext(self.cx) } else { ret };
            let ty = LLVMFunctionType(
                new_ret,
                new_params.as_mut_ptr(),
                new_params.len() as u32,
                LLVMIsFunctionVarArg(fn_ty),
            );
            (ty, ret_large, large)
        }
    }

    /// Replaces the definition `f` with one of the Carrot signature, moving its body across.
    unsafe fn rewrite_function(&mut self, f: LLVMValueRef) {
        unsafe {
            let (new_ty, ret_large, large) = self.carrot_signature(LLVMGlobalGetValueType(f));
            let name = value_name(f);
            LLVMSetValueName2(f, c"".as_ptr(), 0);
            let nf = LLVMAddFunction(self.module, cstring(&name).as_ptr(), new_ty);
            LLVMSetLinkage(nf, LLVMGetLinkage(f));
            LLVMSetVisibility(nf, LLVMGetVisibility(f));
            LLVMSetUnnamedAddress(nf, LLVMGetUnnamedAddress(f));
            LLVMSetFunctionCallConv(nf, LLVMGetFunctionCallConv(f));
            let shift = u32::from(ret_large);
            copy_attributes(f, LLVMAttributeFunctionIndex, nf, LLVMAttributeFunctionIndex);
            if !ret_large {
                copy_attributes(f, LLVMAttributeReturnIndex, nf, LLVMAttributeReturnIndex);
            }
            for (i, &l) in large.iter().enumerate() {
                if !l {
                    copy_attributes(f, i as u32 + 1, nf, i as u32 + 1 + shift);
                }
            }
            let subprogram = LLVMGetSubprogram(f);
            if !subprogram.is_null() {
                LLVMSetSubprogram(nf, subprogram);
            }
            for bb in blocks(f) {
                LLVMRemoveBasicBlockFromParent(bb);
                LLVMAppendExistingBasicBlock(nf, bb);
            }
            for (index, attribute) in self.pointer_attributes(ret_large, &large) {
                LLVMAddAttributeAtIndex(nf, index, attribute);
            }
            // A large parameter is read from its address once, at entry; step 2 turns the load into a copy.
            let entry = LLVMGetEntryBasicBlock(nf);
            for (i, &l) in large.iter().enumerate() {
                let old = LLVMGetParam(f, i as u32);
                let new = LLVMGetParam(nf, i as u32 + shift);
                let mut len = 0;
                let old_name = LLVMGetValueName2(old, &mut len);
                LLVMSetValueName2(new, old_name, len);
                if l {
                    LLVMPositionBuilderBefore(self.builder, LLVMGetFirstInstruction(entry));
                    LLVMSetCurrentDebugLocation2(self.builder, std::ptr::null_mut());
                    let value = LLVMBuildLoad2(self.builder, LLVMTypeOf(old), new, c"".as_ptr());
                    LLVMReplaceAllUsesWith(old, value);
                } else {
                    LLVMReplaceAllUsesWith(old, new);
                }
            }
            if ret_large {
                let out = LLVMGetParam(nf, 0);
                for inst in function_instructions(nf) {
                    if LLVMGetInstructionOpcode(inst) == LLVMOpcode::LLVMRet && LLVMGetNumOperands(inst) == 1 {
                        self.at(inst);
                        LLVMBuildStore(self.builder, LLVMGetOperand(inst, 0), out);
                        LLVMBuildRetVoid(self.builder);
                        LLVMInstructionEraseFromParent(inst);
                    }
                }
            }
            // The calls keep their old function type until `rewrite_call` replaces them.
            LLVMReplaceAllUsesWith(f, nf);
            LLVMDeleteFunction(f);
        }
    }

    /// What the optimizer is told of the pointers in a Carrot signature, by attribute index: each is to a slot of the
    /// call's own, and the function neither keeps it nor writes to the one of a parameter.
    unsafe fn pointer_attributes(&self, ret_large: bool, large: &[bool]) -> Vec<(u32, LLVMAttributeRef)> {
        let result = ret_large.then_some((1, false));
        let params = (0..large.len()).filter(|&i| large[i]).map(|i| (i as u32 + 1 + u32::from(ret_large), true));
        let mut out = Vec::new();
        for (index, param) in result.into_iter().chain(params) {
            for name in ["noalias", "captures", "readonly"].iter().take(if param { 3 } else { 2 }) {
                // SAFETY: the kind is one LLVM knows. It takes no value, or zero says the most (`captures(none)`).
                unsafe {
                    let kind = LLVMGetEnumAttributeKindForName(name.as_ptr().cast(), name.len());
                    debug_assert_ne!(kind, 0, "LLVM has no attribute `{name}`");
                    out.push((index, LLVMCreateEnumAttribute(self.cx, kind, 0)));
                }
            }
        }
        out
    }

    /// Replaces the declaration `f` with one of the Carrot signature, as `rewrite_function` does for a definition.
    unsafe fn rewrite_declaration(&mut self, f: LLVMValueRef) {
        unsafe {
            let old_ty = LLVMGlobalGetValueType(f);
            let (new_ty, ret_large, large) = self.carrot_signature(old_ty);
            let name = value_name(f);
            LLVMSetValueName2(f, c"".as_ptr(), 0);
            let nf = LLVMAddFunction(self.module, cstring(&name).as_ptr(), new_ty);
            LLVMSetLinkage(nf, LLVMGetLinkage(f));
            LLVMSetVisibility(nf, LLVMGetVisibility(f));
            LLVMSetUnnamedAddress(nf, LLVMGetUnnamedAddress(f));
            LLVMSetFunctionCallConv(nf, LLVMGetFunctionCallConv(f));
            let shift = u32::from(ret_large);
            copy_attributes(f, LLVMAttributeFunctionIndex, nf, LLVMAttributeFunctionIndex);
            if !ret_large {
                copy_attributes(f, LLVMAttributeReturnIndex, nf, LLVMAttributeReturnIndex);
            }
            for (i, &l) in large.iter().enumerate() {
                if !l {
                    copy_attributes(f, i as u32 + 1, nf, i as u32 + 1 + shift);
                }
            }
            // The calls keep their old function type until `rewrite_call` replaces them.
            LLVMReplaceAllUsesWith(f, nf);
            LLVMDeleteFunction(f);
        }
    }

    /// Where the address of the C function `g` is taken, an internal wrapper with the Carrot signature takes its
    /// place, so that calls through a function pointer can all use the Carrot signature. Direct calls keep `g`.
    unsafe fn wrap_address_uses(&mut self, g: LLVMValueRef) {
        unsafe {
            let users = users(g);
            let direct: Vec<LLVMValueRef> = users
                .iter()
                .copied()
                // A user may be a constant (a table of functions), so it is checked to be a call first.
                .filter(|&u| !LLVMIsACallInst(u).is_null() && LLVMGetCalledValue(u) == g)
                .collect();
            let taken = users.iter().any(|u| !direct.contains(u))
                || direct.iter().any(|&call| (0..LLVMGetNumArgOperands(call)).any(|i| LLVMGetOperand(call, i) == g));
            if !taken {
                return;
            }
            let g_ty = LLVMGlobalGetValueType(g);
            let (w_ty, ret_large, large) = self.carrot_signature(g_ty);
            let name = cstring(&format!("{}.carrot", value_name(g)));
            let w = LLVMAddFunction(self.module, name.as_ptr(), w_ty);
            LLVMSetLinkage(w, LLVMLinkage::LLVMInternalLinkage);
            LLVMReplaceAllUsesWith(g, w);
            for call in direct {
                LLVMSetOperand(call, LLVMGetNumOperands(call) as u32 - 1, g);
            }
            let entry = LLVMAppendBasicBlockInContext(self.cx, w, c"entry".as_ptr());
            LLVMPositionBuilderAtEnd(self.builder, entry);
            LLVMSetCurrentDebugLocation2(self.builder, std::ptr::null_mut());
            let shift = u32::from(ret_large);
            let params = param_types(g_ty);
            let mut args = Vec::new();
            for (i, (&t, &l)) in params.iter().zip(&large).enumerate() {
                let p = LLVMGetParam(w, i as u32 + shift);
                args.push(if l { LLVMBuildLoad2(self.builder, t, p, c"".as_ptr()) } else { p });
            }
            let result = LLVMBuildCall2(self.builder, g_ty, g, args.as_mut_ptr(), args.len() as u32, c"".as_ptr());
            LLVMSetInstructionCallConv(result, LLVMGetFunctionCallConv(g));
            if ret_large {
                LLVMBuildStore(self.builder, result, LLVMGetParam(w, 0));
                LLVMBuildRetVoid(self.builder);
            } else if LLVMGetTypeKind(LLVMGetReturnType(g_ty)) == LLVMTypeKind::LLVMVoidTypeKind {
                LLVMBuildRetVoid(self.builder);
            } else {
                LLVMBuildRet(self.builder, result);
            }
        }
    }

    /// Replaces a call with one of the Carrot signature: a large argument is copied to a slot whose address is
    /// passed, and a large result is returned through a slot the call's uses then read.
    unsafe fn rewrite_call(&mut self, call: LLVMValueRef) {
        unsafe {
            let fn_ty = LLVMGetCalledFunctionType(call);
            let (new_ty, ret_large, large) = self.carrot_signature(fn_ty);
            let function = LLVMGetBasicBlockParent(LLVMGetInstructionParent(call));
            let ret_ty = LLVMGetReturnType(fn_ty);
            let ret_slot = ret_large.then(|| self.value_slot(function, ret_ty));
            self.results.extend(ret_slot);
            let arg_slots: Vec<Option<LLVMValueRef>> = (0..large.len())
                .map(|i| large[i].then(|| self.value_slot(function, LLVMTypeOf(LLVMGetOperand(call, i as u32)))))
                .collect();
            self.at(call);
            let mut args: Vec<LLVMValueRef> = ret_slot.into_iter().collect();
            for (i, slot) in arg_slots.into_iter().enumerate() {
                let arg = LLVMGetOperand(call, i as u32);
                match slot {
                    Some(slot) => {
                        LLVMBuildStore(self.builder, arg, slot);
                        args.push(slot);
                    }
                    None => args.push(arg),
                }
            }
            let callee = LLVMGetCalledValue(call);
            let new = LLVMBuildCall2(self.builder, new_ty, callee, args.as_mut_ptr(), args.len() as u32, c"".as_ptr());
            LLVMSetInstructionCallConv(new, LLVMGetInstructionCallConv(call));
            let count = LLVMGetCallSiteAttributeCount(call, LLVMAttributeFunctionIndex);
            let mut attributes = vec![std::ptr::null_mut(); count as usize];
            LLVMGetCallSiteAttributes(call, LLVMAttributeFunctionIndex, attributes.as_mut_ptr());
            for attribute in attributes {
                LLVMAddCallSiteAttribute(new, LLVMAttributeFunctionIndex, attribute);
            }
            for (index, attribute) in self.pointer_attributes(ret_large, &large) {
                LLVMAddCallSiteAttribute(new, index, attribute);
            }
            if let Some(slot) = ret_slot {
                let value = LLVMBuildLoad2(self.builder, ret_ty, slot, c"".as_ptr());
                LLVMReplaceAllUsesWith(call, value);
            } else if LLVMGetTypeKind(ret_ty) != LLVMTypeKind::LLVMVoidTypeKind {
                LLVMReplaceAllUsesWith(call, new);
            }
            LLVMInstructionEraseFromParent(call);
        }
    }

    // --- Step 2: values ------------------------------------------------------------------------------------------

    /// Moves the large aggregate values of the function `f` into stack slots.
    unsafe fn demote(&mut self, f: LLVMValueRef) {
        unsafe {
            let mut demoted = Vec::new();
            let mut constant_stores = Vec::new();
            for inst in function_instructions(f) {
                let op = LLVMGetInstructionOpcode(inst);
                if op == LLVMOpcode::LLVMStore {
                    let value = LLVMGetOperand(inst, 0);
                    if !LLVMIsAConstant(value).is_null() && self.is_large(LLVMTypeOf(value)) {
                        constant_stores.push(inst);
                    }
                    continue;
                }
                let produces = matches!(
                    op,
                    LLVMOpcode::LLVMLoad
                        | LLVMOpcode::LLVMInsertValue
                        | LLVMOpcode::LLVMExtractValue
                        | LLVMOpcode::LLVMPHI
                        | LLVMOpcode::LLVMSelect
                        | LLVMOpcode::LLVMFreeze
                );
                if produces && self.is_large(LLVMTypeOf(inst)) {
                    demoted.push(inst);
                }
            }
            if demoted.is_empty() && constant_stores.is_empty() {
                return;
            }
            self.homes.clear();
            for &inst in &demoted {
                let load = LLVMGetInstructionOpcode(inst) == LLVMOpcode::LLVMLoad;
                let home = if load && self.results.contains(&LLVMGetOperand(inst, 0)) {
                    // Only the call writes the slot, and it does not run again before the value is made again.
                    Home { ptr: LLVMGetOperand(inst, 0), align: self.align(LLVMTypeOf(inst)), fresh: true }
                } else if self.load_reuses_source(inst) {
                    Home { ptr: LLVMGetOperand(inst, 0), align: LLVMGetAlignment(inst).max(1), fresh: false }
                } else {
                    let ty = LLVMTypeOf(inst);
                    Home { ptr: self.value_slot(f, ty), align: self.align(ty), fresh: true }
                };
                self.homes.insert(inst, home);
            }
            for &inst in &demoted {
                self.produce(f, inst);
            }
            for &inst in &demoted {
                for user in users(inst) {
                    if !self.homes.contains_key(&user) {
                        self.consume(user, inst);
                    }
                }
            }
            for store in constant_stores {
                self.at(store);
                self.write_to(LLVMGetOperand(store, 0), LLVMGetOperand(store, 1), LLVMGetAlignment(store));
                LLVMInstructionEraseFromParent(store);
            }
            for &inst in &demoted {
                LLVMReplaceAllUsesWith(inst, LLVMGetPoison(LLVMTypeOf(inst)));
            }
            for inst in demoted {
                LLVMInstructionEraseFromParent(inst);
            }
            self.homes.clear();
        }
    }

    /// Makes each `load` of an aggregate and the `store` that directly follows it one `memmove`.
    unsafe fn copies(&mut self, f: LLVMValueRef) {
        unsafe {
            for load in function_instructions(f) {
                if !self.load_reuses_source(load) || self.leaf_count(LLVMTypeOf(load)) < COPIED_AGGREGATE_LEAVES {
                    continue;
                }
                let store = LLVMGetNextInstruction(load);
                if LLVMGetInstructionOpcode(store) != LLVMOpcode::LLVMStore || LLVMGetVolatile(store) != 0 {
                    continue;
                }
                // The load is the stored value: an aggregate is never an address.
                let (src, dst) = (LLVMGetOperand(load, 0), LLVMGetOperand(store, 1));
                self.at(store);
                self.memmove(dst, LLVMGetAlignment(store), src, LLVMGetAlignment(load), LLVMTypeOf(load));
                LLVMInstructionEraseFromParent(store);
                LLVMInstructionEraseFromParent(load);
            }
        }
    }

    /// Gives the values of `f` that live within one block a slot together when no two of them live at once.
    unsafe fn share_slots(&mut self, f: LLVMValueRef) {
        unsafe {
            let slots = self.slots.remove(&f).unwrap_or_default();
            if slots.len() < 2 {
                return;
            }
            let mut positions = HashMap::new();
            for (b, block) in blocks(f).into_iter().enumerate() {
                let mut inst = LLVMGetFirstInstruction(block);
                while !inst.is_null() {
                    positions.insert(inst, (b, positions.len()));
                    inst = LLVMGetNextInstruction(inst);
                }
            }
            let mut lives: Vec<(usize, usize, usize, LLVMValueRef)> = slots
                .into_iter()
                .filter_map(|slot| block_life(slot, &positions).map(|(block, first, last)| (first, last, block, slot)))
                .collect();
            lives.sort_unstable_by_key(|life| life.0);
            // For each type, the slots in use and where the last value in each ends.
            let mut shared: HashMap<LLVMTypeRef, Vec<(usize, usize, LLVMValueRef)>> = HashMap::new();
            for (first, last, block, slot) in lives {
                let taken = shared.entry(LLVMGetAllocatedType(slot)).or_default();
                match taken.iter_mut().find(|(b, end, _)| *b != block || *end < first) {
                    Some(free) => {
                        LLVMReplaceAllUsesWith(slot, free.2);
                        LLVMInstructionEraseFromParent(slot);
                        (free.0, free.1) = (block, last);
                    }
                    None => taken.push((block, last, slot)),
                }
            }
        }
    }

    /// Whether `inst` is a non-volatile `load` whose sole use is the immediately following instruction.
    ///
    /// With no instruction between the load and its use, nothing can overwrite the source memory in between, so
    /// the use can read the source address directly instead of copying through a fresh stack slot.
    unsafe fn load_reuses_source(&self, inst: LLVMValueRef) -> bool {
        unsafe {
            if LLVMGetInstructionOpcode(inst) != LLVMOpcode::LLVMLoad || LLVMGetVolatile(inst) != 0 {
                return false;
            }
            let next = LLVMGetNextInstruction(inst);
            if next.is_null() {
                return false;
            }
            let u = users(inst);
            u.len() == 1 && u[0] == next
        }
    }

    /// Writes the value of the demoted instruction `inst` into its slot, where `inst` stood.
    unsafe fn produce(&mut self, f: LLVMValueRef, inst: LLVMValueRef) {
        unsafe {
            let ty = LLVMTypeOf(inst);
            let home = self.homes[&inst];
            match LLVMGetInstructionOpcode(inst) {
                LLVMOpcode::LLVMLoad => {
                    if home.fresh && home.ptr != LLVMGetOperand(inst, 0) {
                        self.at(inst);
                        self.memcpy(home.ptr, home.align, LLVMGetOperand(inst, 0), LLVMGetAlignment(inst), ty);
                    }
                }
                LLVMOpcode::LLVMInsertValue => {
                    self.at(inst);
                    self.write_to(LLVMGetOperand(inst, 0), home.ptr, home.align);
                    let field = self.gep(ty, home.ptr, inst);
                    self.write_to(LLVMGetOperand(inst, 1), field, 1);
                }
                LLVMOpcode::LLVMExtractValue => {
                    let aggregate = LLVMGetOperand(inst, 0);
                    let (source, _) = self.source_ptr(f, aggregate, inst);
                    self.at(inst);
                    let field = self.gep(LLVMTypeOf(aggregate), source, inst);
                    self.memcpy(home.ptr, home.align, field, 1, ty);
                }
                LLVMOpcode::LLVMSelect => {
                    let (a, a_align) = self.source_ptr(f, LLVMGetOperand(inst, 1), inst);
                    let (b, b_align) = self.source_ptr(f, LLVMGetOperand(inst, 2), inst);
                    self.at(inst);
                    let source = LLVMBuildSelect(self.builder, LLVMGetOperand(inst, 0), a, b, c"".as_ptr());
                    self.memcpy(home.ptr, home.align, source, a_align.min(b_align), ty);
                }
                LLVMOpcode::LLVMFreeze => {
                    self.at(inst);
                    self.write_to(LLVMGetOperand(inst, 0), home.ptr, home.align);
                }
                LLVMOpcode::LLVMPHI => {
                    // Each edge writes its value to a slot of the edge's own, and the block copies that slot into
                    // the home: the phis of one block read their incoming values together, as phis do.
                    let incoming = self.entry_alloca(f, ty);
                    for k in 0..LLVMCountIncoming(inst) {
                        let block = LLVMGetIncomingBlock(inst, k);
                        self.at(LLVMGetBasicBlockTerminator(block));
                        self.write_to(LLVMGetIncomingValue(inst, k), incoming, home.align);
                    }
                    let mut first = LLVMGetFirstInstruction(LLVMGetInstructionParent(inst));
                    while LLVMGetInstructionOpcode(first) == LLVMOpcode::LLVMPHI {
                        first = LLVMGetNextInstruction(first);
                    }
                    LLVMPositionBuilderBefore(self.builder, first);
                    LLVMSetCurrentDebugLocation2(self.builder, std::ptr::null_mut());
                    self.memcpy(home.ptr, home.align, incoming, home.align, ty);
                }
                _ => unreachable!("only the producing instructions are demoted"),
            }
        }
    }

    /// Makes `user` read the demoted value `inst` from its slot.
    unsafe fn consume(&mut self, user: LLVMValueRef, inst: LLVMValueRef) {
        unsafe {
            let ty = LLVMTypeOf(inst);
            let home = self.homes[&inst];
            match LLVMGetInstructionOpcode(user) {
                LLVMOpcode::LLVMStore if LLVMGetOperand(user, 0) == inst => {
                    let dst = LLVMGetOperand(user, 1);
                    if dst != home.ptr {
                        self.at(user);
                        if home.fresh {
                            self.memcpy(dst, LLVMGetAlignment(user), home.ptr, home.align, ty);
                        } else {
                            self.memmove(dst, LLVMGetAlignment(user), home.ptr, home.align, ty);
                        }
                    }
                    LLVMInstructionEraseFromParent(user);
                }
                LLVMOpcode::LLVMExtractValue => {
                    self.at(user);
                    let field = self.gep(ty, home.ptr, user);
                    let value = LLVMBuildLoad2(self.builder, LLVMTypeOf(user), field, c"".as_ptr());
                    LLVMSetAlignment(value, 1);
                    LLVMReplaceAllUsesWith(user, value);
                    LLVMInstructionEraseFromParent(user);
                }
                _ => {
                    // A use that cannot read memory (a C call's by-value argument, an exported function's return)
                    // reads the whole value back.
                    for k in 0..LLVMGetNumOperands(user) as u32 {
                        if LLVMGetOperand(user, k) == inst {
                            self.at(user);
                            let value = LLVMBuildLoad2(self.builder, ty, home.ptr, c"".as_ptr());
                            LLVMSetAlignment(value, home.align);
                            LLVMSetOperand(user, k, value);
                        }
                    }
                }
            }
        }
    }

    /// Writes `value` to `dst` at the builder's position.
    unsafe fn write_to(&mut self, value: LLVMValueRef, dst: LLVMValueRef, dst_align: u32) {
        unsafe {
            let ty = LLVMTypeOf(value);
            if let Some(&home) = self.homes.get(&value) {
                if dst != home.ptr {
                    if home.fresh {
                        self.memcpy(dst, dst_align, home.ptr, home.align, ty);
                    } else {
                        self.memmove(dst, dst_align, home.ptr, home.align, ty);
                    }
                }
            } else if !LLVMIsAConstant(value).is_null() && self.is_large(ty) {
                if LLVMIsUndef(value) != 0 || LLVMIsPoison(value) != 0 {
                    return;
                }
                if LLVMIsNull(value) != 0 {
                    let zero = LLVMConstInt(LLVMInt8TypeInContext(self.cx), 0, 0);
                    LLVMBuildMemSet(self.builder, dst, zero, self.size(ty), dst_align);
                } else {
                    let global = self.constant_global(value);
                    let align = self.align(ty);
                    self.memcpy(dst, dst_align, global, align, ty);
                }
            } else {
                let store = LLVMBuildStore(self.builder, value, dst);
                LLVMSetAlignment(store, dst_align);
            }
        }
    }

    /// The address and alignment of a copy of the large value `value`, for an instruction `before` that reads it.
    unsafe fn source_ptr(&mut self, f: LLVMValueRef, value: LLVMValueRef, before: LLVMValueRef) -> (LLVMValueRef, u32) {
        unsafe {
            if let Some(&home) = self.homes.get(&value) {
                return (home.ptr, home.align);
            }
            let ty = LLVMTypeOf(value);
            let align = self.align(ty);
            if !LLVMIsAConstant(value).is_null() {
                return (self.constant_global(value), align);
            }
            let slot = self.value_slot(f, ty);
            self.at(before);
            LLVMBuildStore(self.builder, value, slot);
            (slot, align)
        }
    }

    unsafe fn constant_global(&mut self, value: LLVMValueRef) -> LLVMValueRef {
        unsafe {
            if let Some(&global) = self.constants.get(&value) {
                return global;
            }
            let ty = LLVMTypeOf(value);
            let global = LLVMAddGlobal(self.module, ty, c"carrot.const".as_ptr());
            LLVMSetInitializer(global, value);
            LLVMSetGlobalConstant(global, 1);
            LLVMSetLinkage(global, LLVMLinkage::LLVMPrivateLinkage);
            LLVMSetUnnamedAddress(global, inkwell::llvm_sys::LLVMUnnamedAddr::LLVMGlobalUnnamedAddr);
            LLVMSetAlignment(global, self.align(ty));
            self.constants.insert(value, global);
            global
        }
    }

    // --- Helpers -------------------------------------------------------------------------------------------------

    /// Positions the builder before `inst`, with its debug location.
    unsafe fn at(&self, inst: LLVMValueRef) {
        unsafe {
            LLVMPositionBuilderBefore(self.builder, inst);
            LLVMSetCurrentDebugLocation2(self.builder, LLVMInstructionGetDebugLoc(inst));
        }
    }

    /// A stack slot for a `ty` at the start of `f`'s entry block. The builder is left there.
    unsafe fn entry_alloca(&mut self, f: LLVMValueRef, ty: LLVMTypeRef) -> LLVMValueRef {
        unsafe {
            let entry = LLVMGetEntryBasicBlock(f);
            LLVMPositionBuilderBefore(self.builder, LLVMGetFirstInstruction(entry));
            LLVMSetCurrentDebugLocation2(self.builder, std::ptr::null_mut());
            let slot = LLVMBuildAlloca(self.builder, ty, c"".as_ptr());
            LLVMSetAlignment(slot, self.align(ty));
            slot
        }
    }

    /// A stack slot in `f` for one value of type `ty`, which is written before it is read.
    unsafe fn value_slot(&mut self, f: LLVMValueRef, ty: LLVMTypeRef) -> LLVMValueRef {
        // SAFETY: as for `entry_alloca`.
        let slot = unsafe { self.entry_alloca(f, ty) };
        self.slots.entry(f).or_default().push(slot);
        slot
    }

    /// The address of the field an `insertvalue` or `extractvalue` names, inside the aggregate of type `ty` at
    /// `base`.
    unsafe fn gep(&self, ty: LLVMTypeRef, base: LLVMValueRef, inst: LLVMValueRef) -> LLVMValueRef {
        unsafe {
            let count = LLVMGetNumIndices(inst) as usize;
            let indices = std::slice::from_raw_parts(LLVMGetIndices(inst), count);
            let mut gep: Vec<LLVMValueRef> = vec![LLVMConstInt(self.i32_ty, 0, 0)];
            gep.extend(indices.iter().map(|&i| LLVMConstInt(self.i32_ty, u64::from(i), 0)));
            LLVMBuildInBoundsGEP2(self.builder, ty, base, gep.as_mut_ptr(), gep.len() as u32, c"".as_ptr())
        }
    }

    unsafe fn memcpy(&self, dst: LLVMValueRef, dst_align: u32, src: LLVMValueRef, src_align: u32, ty: LLVMTypeRef) {
        unsafe {
            LLVMBuildMemCpy(self.builder, dst, dst_align.max(1), src, src_align.max(1), self.size(ty));
        }
    }

    unsafe fn memmove(&self, dst: LLVMValueRef, dst_align: u32, src: LLVMValueRef, src_align: u32, ty: LLVMTypeRef) {
        unsafe {
            LLVMBuildMemMove(self.builder, dst, dst_align.max(1), src, src_align.max(1), self.size(ty));
        }
    }

    unsafe fn size(&self, ty: LLVMTypeRef) -> LLVMValueRef {
        unsafe { LLVMConstInt(self.size_ty, LLVMStoreSizeOfType(self.target, ty), 0) }
    }

    unsafe fn align(&self, ty: LLVMTypeRef) -> u32 {
        unsafe { LLVMABIAlignmentOfType(self.target, ty) }
    }

    /// Whether `ty` is an array or struct with at least [`LARGE_AGGREGATE_LEAVES`] scalars in it.
    unsafe fn is_large(&mut self, ty: LLVMTypeRef) -> bool {
        unsafe { self.leaf_count(ty) >= LARGE_AGGREGATE_LEAVES }
    }

    unsafe fn leaf_count(&mut self, ty: LLVMTypeRef) -> u64 {
        unsafe {
            if let Some(&n) = self.leaves.get(&ty) {
                return n;
            }
            let n = match LLVMGetTypeKind(ty) {
                LLVMTypeKind::LLVMArrayTypeKind => {
                    LLVMGetArrayLength2(ty).saturating_mul(self.leaf_count(LLVMGetElementType(ty)))
                }
                LLVMTypeKind::LLVMStructTypeKind => (0..LLVMCountStructElementTypes(ty))
                    .map(|i| self.leaf_count(LLVMStructGetTypeAtIndex(ty, i)))
                    .fold(0u64, u64::saturating_add),
                _ => 1,
            };
            self.leaves.insert(ty, n);
            n
        }
    }
}

unsafe fn functions(module: LLVMModuleRef) -> Vec<LLVMValueRef> {
    unsafe {
        let mut out = Vec::new();
        let mut f = LLVMGetFirstFunction(module);
        while !f.is_null() {
            out.push(f);
            f = LLVMGetNextFunction(f);
        }
        out
    }
}

unsafe fn blocks(f: LLVMValueRef) -> Vec<LLVMBasicBlockRef> {
    unsafe {
        let mut out = Vec::new();
        let mut bb = LLVMGetFirstBasicBlock(f);
        while !bb.is_null() {
            out.push(bb);
            bb = LLVMGetNextBasicBlock(bb);
        }
        out
    }
}

unsafe fn function_instructions(f: LLVMValueRef) -> Vec<LLVMValueRef> {
    unsafe {
        let mut out = Vec::new();
        for bb in blocks(f) {
            let mut inst = LLVMGetFirstInstruction(bb);
            while !inst.is_null() {
                out.push(inst);
                inst = LLVMGetNextInstruction(inst);
            }
        }
        out
    }
}

/// The block that has every use of `slot`, with the first and the last of them, by their `positions`. `None` when the
/// uses are in several blocks, or the slot's address becomes another value that is not an address inside it.
unsafe fn block_life(
    slot: LLVMValueRef,
    positions: &HashMap<LLVMValueRef, (usize, usize)>,
) -> Option<(usize, usize, usize)> {
    unsafe {
        let mut life: Option<(usize, usize, usize)> = None;
        let mut addresses = vec![slot];
        while let Some(address) = addresses.pop() {
            for user in users(address) {
                match LLVMGetInstructionOpcode(user) {
                    LLVMOpcode::LLVMGetElementPtr => addresses.push(user),
                    LLVMOpcode::LLVMLoad | LLVMOpcode::LLVMStore | LLVMOpcode::LLVMCall => {}
                    _ => return None,
                }
                let &(block, at) = positions.get(&user)?;
                let (known, first, last) = life.unwrap_or((block, at, at));
                if known != block {
                    return None;
                }
                life = Some((block, first.min(at), last.max(at)));
            }
        }
        life
    }
}

/// The distinct users of `value`.
unsafe fn users(value: LLVMValueRef) -> Vec<LLVMValueRef> {
    unsafe {
        let mut out: Vec<LLVMValueRef> = Vec::new();
        let mut use_ = LLVMGetFirstUse(value);
        while !use_.is_null() {
            let user = LLVMGetUser(use_);
            if !out.contains(&user) {
                out.push(user);
            }
            use_ = LLVMGetNextUse(use_);
        }
        out
    }
}

unsafe fn param_types(fn_ty: LLVMTypeRef) -> Vec<LLVMTypeRef> {
    unsafe {
        let mut out = vec![std::ptr::null_mut(); LLVMCountParamTypes(fn_ty) as usize];
        LLVMGetParamTypes(fn_ty, out.as_mut_ptr());
        out
    }
}

pub(crate) unsafe fn copy_attributes(from: LLVMValueRef, from_index: u32, to: LLVMValueRef, to_index: u32) {
    unsafe {
        let count = LLVMGetAttributeCountAtIndex(from, from_index);
        let mut attributes = vec![std::ptr::null_mut(); count as usize];
        LLVMGetAttributesAtIndex(from, from_index, attributes.as_mut_ptr());
        for attribute in attributes {
            LLVMAddAttributeAtIndex(to, to_index, attribute);
        }
    }
}

unsafe fn value_name(value: LLVMValueRef) -> String {
    unsafe {
        let mut len = 0;
        let ptr = LLVMGetValueName2(value, &mut len);
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr.cast::<u8>(), len)).into_owned()
    }
}

fn cstring(text: &str) -> std::ffi::CString {
    std::ffi::CString::new(text).expect("an LLVM symbol name has no NUL byte")
}

#[cfg(test)]
mod tests {
    use super::legalize_large_aggregates;
    use inkwell::context::Context;
    use inkwell::memory_buffer::MemoryBuffer;
    use std::collections::HashSet;

    #[test]
    fn a_carrot_declaration_takes_the_same_signature_as_its_definition() {
        let context = Context::create();
        let module = context.create_module("declarations");
        let large = context.i64_type().array_type(1024);
        let callee_ty = large.fn_type(&[large.into()], false);
        let callee = module.add_function("carrot.callee", callee_ty, None);
        let caller_ty = context.void_type().fn_type(&[], false);
        let caller = module.add_function("carrot.caller", caller_ty, None);
        let entry = context.append_basic_block(caller, "entry");
        let builder = context.create_builder();
        builder.position_at_end(entry);
        let arg = large.const_zero();
        builder.build_call(callee, &[arg.into()], "").unwrap();
        builder.build_return(None).unwrap();

        let c_abi = HashSet::new();
        let carrot: HashSet<String> = ["carrot.callee".to_string()].into_iter().collect();
        legalize_large_aggregates(&module, &c_abi, &carrot, false);

        let callee = module.get_function("carrot.callee").unwrap();
        let ty = callee.get_type();
        assert!(ty.get_return_type().is_none(), "a large return moves to a leading pointer");
        let params = ty.get_param_types();
        assert_eq!(params.len(), 2);
        assert!(params.iter().all(|p| p.is_pointer_type()));
        let ir = module.print_to_string().to_string();
        assert!(
            ir.contains("declare void @carrot.callee(ptr, ptr)") && ir.contains("call void @carrot.callee(ptr "),
            "the declaration and call in the other unit take the Carrot signature:\n{ir}"
        );
        module.verify().unwrap();
    }

    fn legalized(ir: &str, share: bool) -> String {
        let context = Context::create();
        let text = format!("{ir}\0");
        let buffer = MemoryBuffer::create_from_memory_range_copy(&text.as_bytes()[..ir.len()], "legalize");
        let module = context.create_module_from_ir(buffer).unwrap();
        let carrot = module.get_functions().map(|f| f.get_name().to_string_lossy().to_string()).collect();
        legalize_large_aggregates(&module, &HashSet::new(), &carrot, share);
        module.verify().unwrap_or_else(|e| panic!("{}\n{}", e.to_string_lossy(), module.print_to_string().to_string()));
        module.print_to_string().to_string()
    }

    /// Issue #2139: an enum of a few dozen words, passed and returned as one node per word, made instruction selection
    /// and register allocation most of a build.
    #[test]
    fn an_enum_of_33_words_lives_in_memory_and_a_matrix_does_not() {
        let ir = "declare { i32, [32 x i64] } @carrot.make({ i32, [32 x i64] })\n\
                  declare [16 x float] @carrot.matrix([16 x float])\n\
                  define void @carrot.main(ptr %out, ptr %m) {\n\
                    %v = load { i32, [32 x i64] }, ptr %out\n\
                    %w = insertvalue { i32, [32 x i64] } %v, i32 1, 0\n\
                    %r = call { i32, [32 x i64] } @carrot.make({ i32, [32 x i64] } %w)\n\
                    store { i32, [32 x i64] } %r, ptr %out\n\
                    %a = load [16 x float], ptr %m\n\
                    %b = call [16 x float] @carrot.matrix([16 x float] %a)\n\
                    store [16 x float] %b, ptr %m\n\
                    ret void }\n";
        let out = legalized(ir, false);
        assert!(
            out.contains("declare void @carrot.make(ptr, ptr)")
                && out.contains("call void @carrot.make(ptr noalias captures(none) ")
                && out.contains(", ptr noalias readonly captures(none) "),
            "{out}"
        );
        for op in ["load", "store", "insertvalue"] {
            assert!(!out.contains(&format!("{op} {{ i32, [32 x i64] }}")), "{op}:\n{out}");
        }
        assert!(out.contains("call [16 x float] @carrot.matrix([16 x float]"), "{out}");
    }

    #[test]
    fn a_call_result_is_read_where_the_call_wrote_it() {
        let ir = "declare [40 x i64] @carrot.make()\n\
                  define i64 @carrot.main() {\n\
                    %r = call [40 x i64] @carrot.make()\n\
                    %a = extractvalue [40 x i64] %r, 0\n\
                    %b = extractvalue [40 x i64] %r, 39\n\
                    %c = add i64 %a, %b\n\
                    ret i64 %c }\n";
        let out = legalized(ir, false);
        assert_eq!(out.matches("= alloca").count(), 1, "{out}");
        assert!(!out.contains("memcpy"), "{out}");
    }

    #[test]
    fn values_share_a_slot_only_when_they_do_not_live_at_once() {
        // `%x` and `%y` live together, `%z` after them; `%k` is read in another block, so its slot is its own.
        let ir = "declare void @carrot.use([40 x i64])\n\
                  declare void @carrot.two([40 x i64], [40 x i64])\n\
                  declare [40 x i64] @carrot.make()\n\
                  define void @carrot.main(i1 %c) {\n\
                  entry:\n\
                    %k = call [40 x i64] @carrot.make()\n\
                    %x = call [40 x i64] @carrot.make()\n\
                    %y = call [40 x i64] @carrot.make()\n\
                    call void @carrot.two([40 x i64] %x, [40 x i64] %y)\n\
                    %z = call [40 x i64] @carrot.make()\n\
                    call void @carrot.use([40 x i64] %z)\n\
                    br i1 %c, label %then, label %done\n\
                  then:\n\
                    call void @carrot.use([40 x i64] %k)\n\
                    ret void\n\
                  done:\n\
                    ret void }\n";
        // A slot for each of the four values and the four arguments, or `%k`'s and the three that are in use at once.
        assert_eq!(legalized(ir, false).matches("= alloca").count(), 8);
        let out = legalized(ir, true);
        assert_eq!(out.matches("= alloca").count(), 4, "{out}");
        let result = |name: usize| -> String {
            let call = out.lines().filter(|l| l.contains("call void @carrot.make(")).nth(name).unwrap();
            call.rsplit(' ').next().unwrap().trim_end_matches(')').to_string()
        };
        assert_ne!(result(1), result(2), "`%x` and `%y` live at once:\n{out}");
        assert!((1..4).all(|i| result(i) != result(0)), "`%k` outlives its block:\n{out}");
        assert!(result(3) == result(1) || result(3) == result(2), "`%z` takes a slot that is free:\n{out}");
    }
}
