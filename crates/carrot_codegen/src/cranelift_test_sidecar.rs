//! Mixed development tests: LLVM owns the ordinary test process, all its error paths, and its
//! allocator. This object owns only explicitly declared, effect-free scalar bodies, never `main`.
use super::*;
use crate::emit::library_code::Selection;
use carrot_tir::visit::{Visit, walk_expr};
use std::collections::{BTreeMap, HashSet};

fn abi_word(ty: &Ty) -> bool {
    matches!(ty, Ty::Int(tir::IntTy::I32 | tir::IntTy::I64 | tir::IntTy::U32 | tir::IntTy::U64))
}

/// Default deny: no implicit cleanups, host ABI calls, panics, heap accesses or unbounded loops.
/// Boolean temporaries are allowed internally; bool is not admitted across the native object ABI.
struct Pure {
    overflow: bool,
    nodes: usize,
    ok: bool,
}
impl Visit for Pure {
    fn expr(&mut self, e: &Expr) {
        self.nodes += 1;
        self.ok &= self.nodes <= 1024 && (abi_word(&e.ty) || matches!(e.ty, Ty::Bool | Ty::Unit | Ty::Never));
        self.ok &= match &e.kind {
            K::Unit | K::Int(_) | K::Bool(_) | K::Local(_) | K::Block(_) | K::If(..) | K::Return(_) => true,
            K::Binary(op, _, _) => {
                matches!(
                    op,
                    BinOp::BitAnd
                        | BinOp::BitOr
                        | BinOp::BitXor
                        | BinOp::Eq
                        | BinOp::Ne
                        | BinOp::Lt
                        | BinOp::Le
                        | BinOp::Gt
                        | BinOp::Ge
                        | BinOp::And
                        | BinOp::Or
                ) || (!self.overflow && matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul))
            }
            K::Unary(UnOp::Not, _) => true,
            _ => false,
        };
        if self.ok {
            walk_expr(self, e);
        }
    }
}

/// Admit exactly those bodies whose native ABI and effects are independent of the test runtime.
pub(super) fn selection(
    program: &Program,
    entry_files: std::ops::Range<usize>,
    options: &CraneliftOptions,
) -> BTreeMap<usize, String> {
    let mut names = BTreeMap::new();
    if !(native_linux() || native_apple_aot() || native_windows_aot()) {
        return names;
    }
    let reach =
        Selection { program, library_code: crate::LibraryCode::Inline, library: false, owned: &[], imported: &[] }
            .reachable();
    let occupied: HashSet<_> = program
        .externs
        .iter()
        .map(|e| e.symbol.as_str())
        .chain(program.functions.made().filter(|(_, f)| f.exported).map(|(_, f)| f.name.as_str()))
        .collect();
    // Distinct instantiations with the same spelling must not alias an object symbol.
    let mut seen = HashSet::new();
    let mut duplicate = HashSet::new();
    for (_, f) in program.functions.made() {
        if !seen.insert(f.name.as_str()) {
            duplicate.insert(f.name.as_str());
        }
    }
    for (id, f) in program.functions.made() {
        if !reach.functions[id]
            || !entry_files.contains(&(f.span.file.0 as usize))
            || duplicate.contains(f.name.as_str())
            || !f.body_checked
            || f.symbolic
            || f.exported
            || program.signatures[id].track_caller
            || program.precompiled.as_ref().is_some_and(|p| p.owner(id).is_some())
            || !abi_word(&f.ret)
            || f.params.len() > 8
            || f.locals.len() > 128
            || f.params.iter().any(|p| !abi_word(&f.locals[p.0].ty))
            || f.locals.iter().any(|p| p.ref_param || !(abi_word(&p.ty) || matches!(p.ty, Ty::Bool)))
        {
            continue;
        }
        let mut pure = Pure { overflow: options.overflow_checks, nodes: 0, ok: true };
        pure.block(&f.body);
        if !pure.ok {
            continue;
        }
        // Cannot clash with an ordinary Carrot symbol (`carrot.`) or a C import/export. Keep
        // the name stable across unrelated declaration insertions, so cached LLVM callers remain valid.
        let name = format!("__carrot.clif.test.{}", f.name);
        if occupied.contains(name.as_str()) {
            continue;
        }
        names.insert(id, name);
    }
    names
}

/// Write a relocatable *without* process entry, runtime, statics, or archive ownership changes.
/// Empty selection never writes an object. Map keys are checked function IDs in the entry
/// package; public C functions and already-compiled dependency symbols are excluded.
pub fn emit_test_sidecar(
    program: &Program,
    sources: &SourceMap,
    entry_files: std::ops::Range<usize>,
    path: &Path,
    options: &CraneliftOptions,
    cache: Option<&crate::ObjectCache>,
) -> Result<BTreeMap<usize, String>, String> {
    let names = selection(program, entry_files, options);
    if names.is_empty() {
        return Ok(names);
    }
    let ids = names.keys().copied().collect::<Vec<_>>();
    let builder = ObjectBuilder::new(native_isa(Output::Object(cache))?, "carrot-test-leaves", default_libcall_names())
        .map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(builder);
    let mut functions = vec![None; program.functions.len()];
    for &id in &ids {
        let f = &program.functions[id];
        let sig = signature(&module, program, f, false)?;
        functions[id] = Some(module.declare_function(&names[&id], Linkage::Export, &sig).map_err(|e| e.to_string())?);
    }
    define_bodies(
        program,
        sources,
        options,
        &ids,
        &mut module,
        false,
        Output::Object(cache),
        RuntimeCalls::None,
        &functions,
    )?;
    let bytes = module.finish().emit().map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| format!("cannot write test sidecar `{}`: {e}", path.display()))?;
    Ok(names)
}
