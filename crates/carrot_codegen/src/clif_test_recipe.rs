//! A bounded, process-local recipe of checked scalar TIR, not native machine code.
//! Each child lowers its functions into a fresh Cranelift JITModule without writing objects.
use super::*;
use carrot_ctlib::codec::{Decoder, Encoder};
use carrot_diag::FileId;
use carrot_tir::visit::{VisitMut, walk_expr_mut};
use std::collections::{BTreeMap, BTreeSet};

type Recipe = (bool, bool, Option<usize>, Vec<Function>, Vec<Option<(String, String)>>);

struct Rebase<'a> {
    functions: &'a BTreeMap<usize, usize>,
    files: BTreeSet<FileId>,
    unknown: bool,
}
impl VisitMut for Rebase<'_> {
    fn expr(&mut self, expr: &mut Expr) {
        self.files.insert(expr.span.file);
        if let K::Call(id, ..) = &mut expr.kind {
            if let Some(new) = self.functions.get(&id.0) {
                id.0 = *new;
            } else {
                self.unknown = true;
            }
        }
        walk_expr_mut(self, expr);
    }
}
fn pack(
    program: &Program,
    sources: &SourceMap,
    options: &CraneliftOptions,
    ids: &[usize],
    main: Option<usize>,
) -> Result<Vec<u8>, String> {
    let indexes = ids.iter().copied().enumerate().map(|(i, id)| (id, i)).collect::<BTreeMap<_, _>>();
    let mut rebase = Rebase { functions: &indexes, files: BTreeSet::new(), unknown: false };
    let mut functions = Vec::with_capacity(ids.len());
    for id in ids {
        let mut f = program.functions[*id].clone();
        f.memory = Default::default();
        rebase.files.insert(f.span.file);
        rebase.block(&mut f.body);
        functions.push(f);
    }
    if rebase.unknown {
        return Err("checked JIT recipe contains an unresolved call".into());
    }
    let files = sources
        .iter()
        .map(|(id, f)| rebase.files.contains(&id).then(|| (f.path.clone(), f.text.to_string())))
        .collect::<Vec<_>>();
    let recipe: Recipe =
        (options.overflow_checks, options.debug_assertions, main.map(|id| indexes[&id]), functions, files);
    Ok(Encoder::encode(FileId(0), &recipe))
}

pub fn jit_doc_recipe(program: &Program, sources: &SourceMap, options: &CraneliftOptions) -> Result<Vec<u8>, String> {
    let ids = validate(program, options)?;
    check_automatic(program, options, &ids)?;
    pack(program, sources, options, &ids, program.main.map(|f| f.0))
}

pub fn jit_test_recipe(
    program: &Program,
    sources: &SourceMap,
    files: std::ops::Range<usize>,
    options: &CraneliftOptions,
) -> Result<(BTreeMap<usize, String>, Vec<u8>), String> {
    for symbol in program
        .externs
        .iter()
        .map(|e| e.symbol.as_str())
        .chain(program.functions.made().filter(|(_, f)| f.exported).map(|(_, f)| f.name.as_str()))
    {
        if symbol.starts_with("__carrot.jit.") {
            return Err(format!("native symbol {symbol:?} belongs to the JIT runtime"));
        }
    }
    let names = test_sidecar::selection(program, files, options);
    let ids = names.keys().copied().collect::<Vec<_>>();
    let bytes = pack(program, sources, options, &ids, None)?;
    Ok((names, bytes))
}

pub type LiveRecipe = (JITModule, Vec<(String, *const u8)>, Option<*const u8>);

/// # Safety
/// Only load a bounded, authenticated parent handoff made from the checked frontend in this
/// compiler invocation; this compact exchange omits semantic checks already performed on the program.
pub unsafe fn load_jit_recipe(bytes: &[u8]) -> Result<LiveRecipe, String> {
    if !native_linux() {
        return Err("test JIT requires native Linux".into());
    }
    let (overflow_checks, debug_assertions, main, functions, files): Recipe =
        Decoder::decode(bytes, FileId(0)).map_err(|e| format!("invalid checked JIT recipe: {e:?}"))?;
    if main.is_some_and(|id| id >= functions.len()) {
        return Err("invalid JIT entry".into());
    }
    let ids = (0..functions.len()).collect::<Vec<_>>();
    let signatures = functions.iter().map(|_| tir::Signature::placeholder()).collect::<Vec<_>>().into();
    let program =
        Program { functions: functions.into(), signatures, main: main.map(tir::FuncId), ..Default::default() };
    let mut sources = SourceMap::default();
    for file in files {
        let (path, text) = file.unwrap_or_default();
        sources.add(path, text);
    }
    let options = CraneliftOptions { overflow_checks, debug_assertions };
    let mut builder = JITBuilder::with_isa(native_isa(Output::Jit)?, default_libcall_names());
    builder.symbol("write", libc::write as *const u8);
    builder.symbol("abort", libc::abort as *const u8);
    builder.symbol("memcpy", libc::memcpy as *const u8);
    let mut module = JITModule::new(builder);
    if main.is_some() {
        let ids = validate(&program, &options)?;
        check_automatic(&program, &options, &ids)?;
        let entry = compile(&program, &sources, &options, &ids, &mut module, false, Output::Jit)?;
        module.finalize_definitions().map_err(|e| e.to_string())?;
        let addr = module.get_finalized_function(entry);
        return Ok((module, Vec::new(), Some(addr)));
    }
    let dispatch = make_dispatch(&mut module)?;
    let mut declarations = Vec::new();
    for (i, f) in program.functions.made() {
        let sig = signature(&module, &program, f, false)?;
        let name = format!("__carrot.clif.test.{}", f.name);
        let id = module.declare_function(&name, Linkage::Export, &sig).map_err(|e| e.to_string())?;
        debug_assert_eq!(i, declarations.len());
        declarations.push((name, id));
    }
    let funcs = declarations.iter().map(|(_, f)| Some(*f)).collect::<Vec<_>>();
    define_bodies(&program, &sources, &options, &ids, &mut module, false, Output::Jit, RuntimeCalls::None, &funcs)?;
    module.finalize_definitions().map_err(|e| e.to_string())?;
    declarations.push(("__carrot.jit.dispatch".into(), dispatch));
    let addresses = declarations.into_iter().map(|(name, f)| (name, module.get_finalized_function(f))).collect();
    Ok((module, addresses, None))
}

/// O(1) checked ordinary-case dispatch. Negative hook indices and out-of-table fuzz targets
/// return -1 to the canonical runtime; no out-of-range load occurs for either.
fn make_dispatch(module: &mut JITModule) -> Result<FuncId, String> {
    let ptr = module.target_config().pointer_type();
    let mut sig = module.make_signature();
    sig.params.extend([AbiParam::new(types::I32), AbiParam::new(types::I32), AbiParam::new(ptr)]);
    sig.returns.push(AbiParam::new(types::I32));
    let id = module.declare_function("__carrot.jit.dispatch", Linkage::Export, &sig).map_err(|e| e.to_string())?;
    let mut callback = module.make_signature();
    callback.returns.push(AbiParam::new(types::I32));
    let mut context = module.make_context();
    context.func.signature = sig;
    let callback = context.func.import_signature(callback);
    let mut front = FunctionBuilderContext::new();
    let mut b = FunctionBuilder::new(&mut context.func, &mut front);
    let entry = b.create_block();
    let run = b.create_block();
    let other = b.create_block();
    b.append_block_params_for_function_params(entry);
    b.switch_to_block(entry);
    let [index, n, table] = [b.block_params(entry)[0], b.block_params(entry)[1], b.block_params(entry)[2]];
    let valid = b.ins().icmp(ir::condcodes::IntCC::UnsignedLessThan, index, n);
    b.ins().brif(valid, run, &[], other, &[]);
    b.switch_to_block(other);
    let missing = b.ins().iconst(types::I32, -1);
    b.ins().return_(&[missing]);
    b.switch_to_block(run);
    let ix = b.ins().uextend(ptr, index);
    let offset = b.ins().imul_imm(ix, i64::from(ptr.bytes()));
    let slot = b.ins().iadd(table, offset);
    let addr = b.ins().load(ptr, MemFlags::trusted(), slot, 0);
    let call = b.ins().call_indirect(callback, addr, &[]);
    let code = b.inst_results(call)[0];
    b.ins().return_(&[code]);
    b.seal_all_blocks();
    b.finalize();
    module.define_function(id, &mut context).map_err(|e| e.to_string())?;
    Ok(id)
}
