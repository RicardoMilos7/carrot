//! Materialize a checked test dispatcher in an isolated child. The parent generated both inputs:
//! normal LLVM bitcode keeps the language runtime ABI; Cranelift supplies real native function bodies.
//! Neither compiling the dispatcher nor executing it invokes an external linker.

use inkwell::llvm_sys::{
    LLVMTypeKind,
    analysis::*,
    bit_reader::LLVMParseBitcodeInContext2,
    core::*,
    error::*,
    orc2::{lljit::*, *},
};
use std::ffi::{CStr, CString};
use std::ptr;

unsafe fn result(error: LLVMErrorRef) -> Result<(), String> {
    if error.is_null() {
        return Ok(());
    }
    // SAFETY: this error has one owner; retrieving its message consumes it.
    unsafe {
        let msg = LLVMGetErrorMessage(error);
        let text = CStr::from_ptr(msg).to_string_lossy().into_owned();
        LLVMDisposeErrorMessage(msg);
        Err(text)
    }
}

struct Engine(LLVMOrcLLJITRef);
impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: this is the unique owner, outliving all symbols obtained from the engine.
        unsafe {
            let _ = result(LLVMOrcDisposeLLJIT(self.0));
        }
    }
}

/// Publish a symbol whose allocation outlives all generated users.
unsafe fn bind(engine: LLVMOrcLLJITRef, dylib: LLVMOrcJITDylibRef, name: &CStr, address: usize) -> Result<(), String> {
    // SAFETY: ORC interns and takes ownership of the symbol entry; the MaterializationUnit
    // transfers to the dylib on success, and remains ours on failure.
    unsafe {
        let mut pair = LLVMOrcCSymbolMapPair {
            Name: LLVMOrcLLJITMangleAndIntern(engine, name.as_ptr()),
            Sym: LLVMJITEvaluatedSymbol {
                Address: address as u64,
                Flags: LLVMJITSymbolFlags {
                    GenericFlags: LLVMJITSymbolGenericFlags::LLVMJITSymbolGenericFlagsExported as u8
                        | LLVMJITSymbolGenericFlags::LLVMJITSymbolGenericFlagsCallable as u8,
                    TargetFlags: 0,
                },
            },
        };
        let unit = LLVMOrcAbsoluteSymbols(&mut pair, 1);
        let err = LLVMOrcJITDylibDefine(dylib, unit);
        if !err.is_null() {
            LLVMOrcDisposeMaterializationUnit(unit);
        }
        result(err)
    }
}

/// Run the parent-prepared program after full symbol resolution. `ready` signals successful
/// materialization before user code so a loader error never passes as an expected panic.
///
/// # Safety
/// Both buffers must be trusted outputs of this compiler/target from the SAME checked program.
/// Only call in the dedicated test subprocess. Code can abort, start threads, or call exit.
/// The caller must exit the process immediately after returning (native cleanup handlers can
/// reference JIT code for the remainder of process lifetime).
pub unsafe fn run(
    bitcode: Option<&[u8]>,
    recipe: &[u8],
    argv: &[CString],
    ready: impl FnOnce() -> Result<(), String>,
) -> Result<i32, String> {
    use inkwell::targets::{InitializationConfig, Target};
    Target::initialize_native(&InitializationConfig::default())?;
    // SAFETY: ownership of each LLVM resource is transferred exactly once. Buffers copy their
    // input; the engine is retained until process exit once user code may hold an address.
    unsafe {
        let (leaves, addresses, entry) = crate::cranelift::load_jit_recipe(recipe)?;
        if let Some(entry) = entry {
            if bitcode.is_some() {
                return Err("doc JIT recipe paired with a test dispatcher".into());
            }
            ready()?;
            let fun: unsafe extern "C" fn() -> i32 = std::mem::transmute(entry);
            let status = fun();
            leaves.free_memory();
            return Ok(status);
        }
        let bitcode = bitcode.ok_or("test JIT recipe missing checked dispatcher")?;
        // Use ORC's host target builder, not the AOT machine template. Its emulated TLS
        // supplies a distinct slot for each OS thread without unsupported native-TLS relocations.
        let mut engine = ptr::null_mut();
        result(LLVMOrcCreateLLJIT(&mut engine, ptr::null_mut()))?;
        let engine = Engine(engine);
        let dylib = LLVMOrcLLJITGetMainJITDylib(engine.0);
        let mut generator = ptr::null_mut();
        result(LLVMOrcCreateDynamicLibrarySearchGeneratorForProcess(
            &mut generator,
            LLVMOrcLLJITGetGlobalPrefix(engine.0),
            None,
            ptr::null_mut(),
        ))?;
        LLVMOrcJITDylibAddGenerator(dylib, generator);
        let memory = |data: &[u8]| {
            LLVMCreateMemoryBufferWithMemoryRangeCopy(data.as_ptr().cast(), data.len(), c"carrot-test".as_ptr())
        };
        for (name, addr) in addresses {
            bind(engine.0, dylib, &CString::new(name).map_err(|e| e.to_string())?, addr as usize)?;
        }
        // LLJIT normally interposes atexit for unloadable JIT libraries. This runtime owns the
        // process and must flush buffered output even on process.exit; register with libc itself.
        bind(engine.0, dylib, c"__carrot.jit.host.atexit", libc::atexit as *const () as usize)?;
        {
            let context = LLVMContextCreate();
            let input = memory(bitcode);
            let mut module = ptr::null_mut();
            let failed = LLVMParseBitcodeInContext2(context, input, &mut module);
            LLVMDisposeMemoryBuffer(input);
            if failed != 0 {
                LLVMContextDispose(context);
                return Err("invalid test harness bitcode".into());
            }
            let mut msg = ptr::null_mut();
            let invalid = LLVMVerifyModule(module, LLVMVerifierFailureAction::LLVMReturnStatusAction, &mut msg);
            if !msg.is_null() {
                LLVMDisposeMessage(msg);
            }
            let entry = LLVMGetNamedFunction(module, c"main".as_ptr());
            let signature_ok =
                !entry.is_null() && LLVMCountBasicBlocks(entry) > 0 && LLVMGetFunctionCallConv(entry) == 0 && {
                    let signature = LLVMGlobalGetValueType(entry);
                    let mut params = [ptr::null_mut(); 2];
                    let i32_ty = LLVMInt32TypeInContext(context);
                    LLVMCountParamTypes(signature) == 2
                        && LLVMIsFunctionVarArg(signature) == 0
                        && LLVMGetReturnType(signature) == i32_ty
                        && {
                            LLVMGetParamTypes(signature, params.as_mut_ptr());
                            params[0] == i32_ty && LLVMGetTypeKind(params[1]) == LLVMTypeKind::LLVMPointerTypeKind
                        }
                };
            if invalid != 0 || !signature_ok {
                LLVMDisposeModule(module);
                LLVMContextDispose(context);
                return Err("invalid checked test dispatcher signature or module".into());
            }
            // The context-switch assembly is in this same monolithic module. ORC derives its
            // interface from LLVM IR; exporting assembly-only symbols would add undeclared
            // definitions when ORC materializes the object. Preserve both routines and all
            // instructions, but make just these internal ELF definitions translation-unit local.
            let mut size = 0;
            let asm = LLVMGetModuleInlineAsm(module, &mut size);
            if size > 0 && !asm.is_null() {
                let text = std::slice::from_raw_parts(asm.cast::<u8>(), size);
                let mut out = Vec::with_capacity(text.len());
                for line in text.split_inclusive(|&byte| byte == b'\n') {
                    let directive = line.strip_suffix(b"\n").unwrap_or(line);
                    let symbol = directive.strip_prefix(b".globl ").or_else(|| directive.strip_prefix(b".weak "));
                    match symbol {
                        Some(name @ (b"carrot_rt_ctx_asm_switch" | b"carrot_rt_ctx_boot")) => {
                            out.extend_from_slice(b".local ");
                            out.extend_from_slice(name);
                            out.push(b'\n');
                        }
                        _ => out.extend_from_slice(line),
                    }
                }
                LLVMSetModuleInlineAsm2(module, out.as_ptr().cast(), out.len());
            }
            let atexit = LLVMGetNamedFunction(module, c"atexit".as_ptr());
            if !atexit.is_null() && LLVMCountBasicBlocks(atexit) == 0 {
                let name = c"__carrot.jit.host.atexit";
                LLVMSetValueName2(atexit, name.as_ptr(), name.to_bytes().len());
            }
            let ts = LLVMOrcCreateNewThreadSafeContextFromLLVMContext(context);
            let module = LLVMOrcCreateNewThreadSafeModule(module, ts);
            LLVMOrcDisposeThreadSafeContext(ts);
            result(LLVMOrcLLJITAddLLVMIRModule(engine.0, dylib, module))?;
        }
        let mut addr = 0;
        result(LLVMOrcLLJITLookup(engine.0, &mut addr, c"main".as_ptr()))?;
        if addr == 0 {
            return Err("no native entry for test JIT".into());
        }
        let argc: i32 = argv.len().try_into().map_err(|_| "too many test arguments")?;
        ready()?;
        // Like argv from a real process entry, both the vector and its strings must remain
        // live for OS threads or exit hooks until process teardown, not merely until main returns.
        let argv = Box::leak(argv.to_vec().into_boxed_slice());
        let pointers = Box::leak(
            argv.iter().map(|s| s.as_ptr()).chain(std::iter::once(ptr::null())).collect::<Vec<_>>().into_boxed_slice(),
        );
        // A test may register atexit handlers or leave worker threads running. The OS reclaims
        // all mappings at process exit; dropping the engine now would invalidate live code.
        std::mem::forget(engine);
        std::mem::forget(leaves);
        let main: unsafe extern "C" fn(i32, *const *const libc::c_char) -> i32 = std::mem::transmute(addr as usize);
        Ok(main(argc, pointers.as_ptr()))
    }
}
