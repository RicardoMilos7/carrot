//! Relocatable body proofs for the common scalar fragment (QL15). This is a second,
//! narrower path after the ordinary full-declaration/registry cache misses. An unsupported
//! name, type, expression, or semantic side effect falls back to the normal checker.
use crate::cache::{Fingerprinter, Fp};
use crate::globals::Global;
use crate::session::{FnItem, Sema};
use carrot_ctlib::codec::{DResult, Decode, Decoder, Encode, Encoder};
use carrot_diag::{SharedBytes, SourceMap, Span};
use carrot_syntax::ast::{self, ExprKind as A};
use carrot_tir::{
    self as tir, ExprKind as K,
    visit::{VisitMut, walk_expr_mut},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    hash::Hash,
};

/// Everything outside free functions still participates. In particular a changed import,
/// constant, alias, type, impl, trait, macro, or package/edition cannot reuse an old proof.
/// Hash gaps, not one marker per declaration: moving or adding a function is not itself a dependency.
pub(crate) fn domain(
    keys: &[String],
    packages: &[crate::Package<'_>],
    lazy: bool,
    entry: (usize, usize),
    mode: crate::EntryMode,
    traces: bool,
    sources: &SourceMap,
) -> Fp {
    let mut h = Fingerprinter::new();
    (keys, lazy, entry, mode, traces, tir::target::current().triple()).hash(&mut h);
    for pkg in packages {
        (&pkg.name, pkg.edition, pkg.is_root, &pkg.deps, pkg.root_module).hash(&mut h);
        for module in &pkg.modules {
            let file = sources.get(module.file);
            (&module.path, &file.path).hash(&mut h);
            let text: &str = &file.text;
            if !pkg.is_root {
                text.hash(&mut h);
                continue;
            }
            let mut free = module
                .ast
                .items
                .iter()
                .filter_map(|item| match item {
                    ast::Item::Fn(f) if f.has_body && !f.is_generated() && f.annotations.is_empty() => Some(f.span),
                    _ => None,
                })
                .collect::<Vec<_>>();
            free.sort_by_key(|s| s.lo);
            let mut at = 0;
            for span in free {
                let (lo, hi) = (span.lo as usize, span.hi as usize);
                if span.file != module.file || lo < at || hi > text.len() {
                    continue;
                }
                let gap = text[at..lo].trim();
                if !gap.is_empty() {
                    gap.hash(&mut h);
                }
                at = hi;
            }
            let tail = text[at..].trim();
            if !tail.is_empty() {
                tail.hash(&mut h);
            }
        }
    }
    h.finish_fp()
}

pub(crate) struct Key {
    signature: Fp,
    bindings: Vec<tir::FuncId>,
}

fn scalar(t: &tir::Ty) -> bool {
    matches!(t, tir::Ty::Unit | tir::Ty::Bool | tir::Ty::Char | tir::Ty::Int(_) | tir::Ty::Float(_))
}

fn header(s: &Sema<'_>, i: usize, item: &FnItem<'_>) -> bool {
    let f = item.decl;
    let sig = &s.globals.sigs[i];
    !item.symbolic
        && !item.is_unsafe
        && !item.is_exported
        && item.check_body
        && item.self_ty.is_none()
        && item.subst.is_empty()
        && f.generics.is_empty()
        && !f.is_generated()
        && !f.is_blocking
        && !f.is_vararg
        && !f.is_const
        && f.annotations.is_empty()
        && f.where_clause.is_empty()
        && f.preds.is_empty()
        && f.params
            .iter()
            .all(|p| p.annotations.is_empty() && p.default.is_none() && matches!(p.kind, ast::ParamKind::Named { .. }))
        && !sig.has_self
        && scalar(&sig.ret)
        && sig.params.iter().all(|p| scalar(&p.ty) && p.default.is_none())
}

impl Key {
    pub fn for_function(s: &Sema<'_>, i: usize, item: &FnItem<'_>, text: Fp) -> Option<Key> {
        if item.decl.span.hi.saturating_sub(item.decl.span.lo) > BYTES as u32
            || !s.globals.packages[s.globals.modules[item.module].package].is_root
            || !header(s, i, item)
        {
            return None;
        }
        let mut globals = BTreeSet::new();
        let locals = item
            .decl
            .params
            .iter()
            .filter_map(|p| match &p.kind {
                ast::ParamKind::Named { name, .. } => Some(name.name.as_str()),
                _ => None,
            })
            .collect();
        if !block(&item.decl.body, &locals, &mut globals) || globals.len() > CAP {
            return None;
        }
        let mut h = Fingerprinter::new();
        (s.mode, s.traces, &item.name, item.module, tir::target::current().triple()).hash(&mut h);
        h.fp(text);
        // Current signature in addition to the spelling catches type-alias resolution changes.
        Encoder::encode(item.decl.span.file, &s.globals.sigs[i]).hash(&mut h);
        let mut bindings = Vec::new();
        for name in globals {
            let Global::Func(id) = s.globals.value(item.module, name)? else { return None };
            let callee = s.fn_items.get(id.0)?;
            if callee.module != item.module || callee.decl.name.name != name || !header(s, id.0, callee) {
                return None;
            }
            // Name is the stable edge; the numeric slot, rebound when loading the TIR, is not.
            (&callee.name, callee.decl.is_priv).hash(&mut h);
            Encoder::encode(callee.decl.span.file, &s.globals.sigs[id.0]).hash(&mut h);
            bindings.push(id);
        }
        Some(Key { signature: h.finish_fp(), bindings })
    }

    fn digest(&self, domain: Fp) -> Fp {
        let mut h = Fingerprinter::new();
        h.fp(domain);
        h.fp(self.signature);
        h.finish_fp()
    }
}

// Only lexical parameter reads, literals, scalar operators and local direct calls. Name uses
// elsewhere (consts, type metadata, methods/traits, derives, closure environments) are not inferred.
fn block<'a>(b: &'a ast::Block, locals: &BTreeSet<&str>, globals: &mut BTreeSet<&'a str>) -> bool {
    b.stmts.iter().all(|s| matches!(s, ast::Stmt::Expr(e) if expr(e,locals,globals)))
}
fn expr<'a>(e: &'a ast::Expr, locals: &BTreeSet<&str>, globals: &mut BTreeSet<&'a str>) -> bool {
    match &e.kind {
        A::Int(_) | A::Float(_) | A::Bool(_) | A::Char(_) | A::Unit => true,
        A::Name { name, args } => args.is_empty() && locals.contains(name.name.as_str()),
        A::Binary(_, a, b) => expr(a, locals, globals) && expr(b, locals, globals),
        A::Unary(_, a) => expr(a, locals, globals),
        A::Block(b) => block(b, locals, globals),
        A::Return(a) => a.as_ref().is_none_or(|a| expr(a, locals, globals)),
        A::If { cond, then_block, else_expr } => {
            expr(cond, locals, globals)
                && block(then_block, locals, globals)
                && else_expr.as_ref().is_none_or(|e| expr(e, locals, globals))
        }
        A::Call(callee, args) => {
            let A::Name { name, args: tys } = &callee.kind else { return false };
            if !tys.is_empty() || locals.contains(name.name.as_str()) {
                return false;
            }
            globals.insert(&name.name);
            args.iter().all(|a| !a.synthetic && a.name.is_none() && !a.mut_marker && expr(&a.expr, locals, globals))
        }
        _ => false,
    }
}

const CAP: usize = 512;
const BYTES: usize = 32 * 1024;
struct Record {
    slots: Vec<tir::FuncId>,
    bytes: SharedBytes,
    used: u64,
}
#[derive(Default)]
pub(crate) struct Store {
    entries: tir::FxHashMap<Fp, Record>,
}

struct Remap<'a> {
    map: &'a BTreeMap<usize, tir::FuncId>,
    valid: bool,
}
impl VisitMut for Remap<'_> {
    fn expr(&mut self, e: &mut tir::Expr) {
        if !scalar(&e.ty) {
            self.valid = false;
            return;
        }
        match &mut e.kind {
            K::Call(f, _, _) => {
                let Some(id) = self.map.get(&f.0) else {
                    self.valid = false;
                    return;
                };
                *f = *id;
            }
            K::Unit
            | K::Int(_)
            | K::Float(_)
            | K::Bool(_)
            | K::Char(_)
            | K::Binary(..)
            | K::Unary(..)
            | K::Block(_)
            | K::Return(_)
            | K::If(..)
            | K::Local(_) => (),
            _ => {
                self.valid = false;
                return;
            }
        }
        walk_expr_mut(self, e);
    }
}
impl Store {
    pub fn reuse(&mut self, key: &Key, domain: Fp, span: Span, now: u64) -> Option<tir::Function> {
        let r = self.entries.get_mut(&key.digest(domain))?;
        if r.slots.len() != key.bindings.len() {
            return None;
        }
        let d = Decoder::new(&[], span.file);
        let mut f = d.context().anchored(span.file, span.lo).try_read(&r.bytes, tir::Function::decode).ok()?;
        let mapping = r.slots.iter().zip(&key.bindings).map(|(old, &new)| (old.0, new)).collect();
        let mut remap = Remap { map: &mapping, valid: true };
        remap.block(&mut f.body);
        if !remap.valid || f.locals.iter().any(|l| !scalar(&l.ty)) || f.span != span {
            return None;
        }
        r.used = now;
        Some(f)
    }
    pub fn save(&mut self, key: &Key, domain: Fp, span: Span, f: &tir::Function, now: u64) {
        if !scalar(&f.ret) || f.locals.iter().any(|l| !scalar(&l.ty)) {
            return;
        }
        let (bytes, covered) = Encoder::new(span.file).anchored(span, |e| f.encode(e));
        if bytes.len() > BYTES || covered.iter().any(|s| s.file != span.file || s.lo < span.lo || s.hi > span.hi) {
            return;
        }
        if self.entries.len() >= CAP {
            self.evict(CAP - 1);
        }
        self.entries.insert(
            key.digest(domain),
            Record { slots: key.bindings.clone(), bytes: SharedBytes::from_vec(bytes), used: now },
        );
    }
    pub fn evict(&mut self, n: usize) {
        if n == 0 {
            self.entries.clear();
            return;
        }
        if self.entries.len() <= n {
            return;
        }
        let mut ages = self.entries.iter().map(|(k, r)| (r.used, *k)).collect::<Vec<_>>();
        ages.sort_by_key(|(age, k)| (*age, k.wide()));
        for (_, k) in ages.into_iter().take(self.entries.len() - n) {
            self.entries.remove(&k);
        }
    }
    pub fn read(&mut self, d: &mut Decoder) -> DResult<()> {
        let mut entries = tir::FxHashMap::default();
        let count = d.count()?;
        if count > CAP {
            return Err(carrot_ctlib::Error::Malformed("too many portable bodies"));
        }
        for _ in 0..count {
            let key = Fp::decode(d)?;
            let slots = Vec::<tir::FuncId>::decode(d)?;
            let b = d.bytes()?;
            if slots.len() > CAP || b.len() > BYTES {
                return Err(carrot_ctlib::Error::Malformed("oversized portable body"));
            }
            entries.insert(key, Record { slots, bytes: SharedBytes::from_vec(b.to_vec()), used: 0 });
        }
        self.entries = entries;
        Ok(())
    }
    pub fn write(&self, e: &mut Encoder) {
        let mut records = self.entries.iter().collect::<Vec<_>>();
        records.sort_by_key(|(k, _)| k.wide());
        e.uint(records.len() as u128);
        for (k, r) in records {
            k.encode(e);
            r.slots.encode(e);
            e.bytes(r.bytes.as_slice());
        }
    }
}
