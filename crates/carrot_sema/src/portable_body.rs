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
    sync::Arc,
};

/// Hash the package context and all untracked syntax, not the position or text of independently
/// resolved declarations. Eligible code cannot perform interface dispatch or consult an impl;
/// imported values, referenced signatures, constants and nominal types have individual edges.
/// Compiler-generated items, annotated declarations and std keep the strict domain.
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
            if pkg.name == "std" {
                text.hash(&mut h);
                continue;
            }
            let mut free = module
                .ast
                .items
                .iter()
                .filter_map(|item| match item {
                    ast::Item::Fn(f) if f.has_body && !f.is_generated() && f.annotations.is_empty() => Some(f.span),
                    ast::Item::Struct(d)
                        if d.generics.is_empty()
                            && d.derives.is_empty()
                            && d.annotations.is_empty()
                            && d.fields.iter().all(|f| f.annotations.is_empty()) =>
                    {
                        Some(d.span)
                    }
                    ast::Item::Enum(d)
                        if d.generics.is_empty()
                            && d.derives.is_empty()
                            && d.annotations.is_empty()
                            && d.variants.iter().all(|v| v.annotations.is_empty()) =>
                    {
                        Some(d.span)
                    }
                    ast::Item::Const(d) if d.kind == ast::ConstKind::Const => Some(d.span),
                    ast::Item::TypeAlias(a) if a.generics.is_empty() => Some(a.span),
                    ast::Item::Interface(i) if i.annotations.is_empty() => Some(i.span),
                    ast::Item::Impl(i)
                        if !i.is_unsafe && i.methods.iter().all(|f| f.annotations.is_empty() && !f.is_generated()) =>
                    {
                        Some(i.span)
                    }
                    _ => None,
                })
                .chain(module.ast.uses.iter().map(|u| u.span))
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
    constants: Vec<tir::ConstId>,
    // Fully qualified type identity to its current declaration slot. The proof covers layout and policy.
    types: Types,
}

fn scalar(t: &tir::Ty) -> bool {
    matches!(t, tir::Ty::Unit | tir::Ty::Bool | tir::Ty::Char | tir::Ty::Int(_) | tir::Ty::Float(_))
}

/// A reference to a primitive has no declaration slot to relocate. Passing a named reference
/// through a plain call does not bypass the separate return-origin/mutation summary fixpoint.
fn scalar_reference(t: &tir::Ty) -> bool {
    matches!(t, tir::Ty::Ref { inner, .. } if scalar(inner))
}

type Types = BTreeMap<(bool, Arc<str>), usize>;

/// Relocate every accepted nominal type by *name*, even when the type table was reordered.
fn rebind_ty(t: &mut tir::Ty, types: &Types) -> bool {
    let is_enum = matches!(t, tir::Ty::Enum(_));
    match t {
        tir::Ty::Struct(a) | tir::Ty::Enum(a) if !a.second_class => {
            if let Some(&id) = types.get(&(is_enum, a.name.clone())) {
                a.id = id;
                true
            } else {
                false
            }
        }
        other => scalar(other) || scalar_reference(other),
    }
}

/// A signature has qualified nominal names as well as indices. Remove the allocation-dependent
/// indices but retain the *entire* rest of the signature (calling convention, argument names, etc.).
fn hash_sig(s: &Sema<'_>, i: usize, h: &mut Fingerprinter) {
    let sig = &s.globals.sigs[i];
    let anchor = s.fn_items[i].decl.span.file;
    if scalar(&sig.ret) && sig.params.iter().all(|p| scalar(&p.ty)) {
        Encoder::fingerprint(anchor, sig).hash(h);
        return;
    }
    let mut sig = sig.clone();
    for t in std::iter::once(&mut sig.ret).chain(sig.params.iter_mut().map(|p| &mut p.ty)) {
        if let tir::Ty::Struct(a) | tir::Ty::Enum(a) = t {
            a.id = 0;
        }
    }
    Encoder::fingerprint(anchor, &sig).hash(h);
}

/// Record every field/variant, ownership and visibility decision consumed by the proven syntax.
/// Recursive, generic, drop-bearing or second-class ADTs stay on the strict path. Nominal
/// comparisons/operators are also refused when validating TIR: they may consult impls/derives.
fn types_for(s: &Sema<'_>, i: usize, types: &mut Types, h: &mut Fingerprinter) -> bool {
    let sig = &s.globals.sigs[i];
    for t in std::iter::once(&sig.ret).chain(sig.params.iter().map(|p| &p.ty)) {
        if scalar(t) || scalar_reference(t) {
            continue;
        }
        let (is_enum, a) = match t {
            tir::Ty::Struct(a) => (false, a),
            tir::Ty::Enum(a) => (true, a),
            _ => return false,
        };
        if a.second_class || a.name.contains('<') || s.globals.has_drop_impl(t) {
            return false;
        }
        if let Some(old) = types.insert((is_enum, a.name.clone()), a.id) {
            if old != a.id {
                return false;
            }
            continue;
        }
        (is_enum, &a.name, s.globals.is_copy(t), s.globals.private_adt_key(t).is_some()).hash(h);
        if is_enum {
            let Some(d) = s.globals.enums.get(a.id) else { return false };
            if d.drop_method.is_some()
                || d.lang.is_some()
                || !d.variants.iter().all(|v| v.fields.iter().all(|f| scalar(&f.ty)))
            {
                return false;
            }
            (&d.name, d.variants.len()).hash(h);
            for v in &d.variants {
                (&v.name, v.shape as u8, v.fields.len()).hash(h);
                for f in &v.fields {
                    (&f.name, &f.ty, f.is_priv).hash(h);
                }
            }
        } else {
            let Some(d) = s.globals.structs.get(a.id) else { return false };
            if d.drop_method.is_some() || d.lang.is_some() || d.is_union || !d.fields.iter().all(|f| scalar(&f.ty)) {
                return false;
            }
            (&d.name, d.repr_c, d.packed, d.fields.len()).hash(h);
            for f in &d.fields {
                (&f.name, &f.ty, f.is_priv).hash(h);
            }
        }
    }
    true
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
        && sig.params.iter().all(|p| p.default.is_none())
}

impl Key {
    pub fn for_function(s: &Sema<'_>, i: usize, item: &FnItem<'_>, text: Fp) -> Option<Key> {
        if item.decl.span.hi.saturating_sub(item.decl.span.lo) > BYTES as u32
            || s.globals.packages[s.globals.modules[item.module].package].name == "std"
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
        hash_sig(s, i, &mut h);
        let mut types = Types::new();
        if !types_for(s, i, &mut types, &mut h) {
            return None;
        }
        let mut bindings = Vec::new();
        let mut constants = Vec::new();
        for (use_kind, name) in globals {
            (use_kind, name).hash(&mut h);
            if use_kind == NameUse::Binding {
                // A new import or declaration can reinterpret a pattern which used to create a
                // local. The full checker rejects constant patterns and bare Option/Result cases.
                // Keep unshadowed lexical bindings only; do not infer from the old typed body.
                if s.globals.value(item.module, name).is_some() || matches!(name, "Some" | "None" | "Ok" | "Err") {
                    return None;
                }
                continue;
            }
            if use_kind == NameUse::Constant {
                // A scalar literal constant is both a stable value dependency and a relocatable
                // ConstId in the cached body. Computed or externally sourced initializers may have
                // dependencies outside their own text: leave them with the ordinary checker.
                let Global::Const(id) = s.globals.value(item.module, name)? else { return None };
                let c = s.const_decls.get(id.0)?;
                let ty = s.globals.const_tys.get(id.0)?;
                if !scalar(ty)
                    || c.decl.kind != ast::ConstKind::Const
                    || (c.module != item.module && c.decl.is_priv)
                    || !matches!(c.decl.value.kind, A::Unit | A::Int(_) | A::Float(_) | A::Char(_) | A::Bool(_))
                {
                    return None;
                }
                let span = c.decl.span;
                let source = &s.sources.get(span.file).text;
                (s.globals.const_names.get(id.0)?, ty, source.get(span.lo as usize..span.hi as usize)?).hash(&mut h);
                constants.push(id);
                continue;
            }
            let Global::Func(id) = s.globals.value(item.module, name)? else { return None };
            let callee = s.fn_items.get(id.0)?;
            let pkg = &s.globals.packages[s.globals.modules[callee.module].package];
            if pkg.name == "std"
                || (callee.module != item.module && callee.decl.is_priv)
                || !header(s, id.0, callee)
                || !types_for(s, id.0, &mut types, &mut h)
            {
                return None;
            }
            // Name is the stable edge; the numeric slot, rebound when loading the TIR, is not.
            (&callee.name, callee.decl.is_priv).hash(&mut h);
            hash_sig(s, id.0, &mut h);
            bindings.push(id);
        }
        Some(Key { signature: h.finish_fp(), bindings, constants, types })
    }

    fn digest(&self, domain: Fp) -> Fp {
        let mut h = Fingerprinter::new();
        h.fp(domain);
        h.fp(self.signature);
        h.finish_fp()
    }
}

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum NameUse {
    Call,
    Constant,
    Binding,
}

// Prove each external name and each negative name lookup at a lexical binding; unknown name
// resolution (methods, associated constants, trait dispatch, etc.) is never inferred.
fn block<'a>(b: &'a ast::Block, locals: &BTreeSet<&str>, globals: &mut BTreeSet<(NameUse, &'a str)>) -> bool {
    let mut scoped = locals.clone();
    b.stmts.iter().all(|s| match s {
        ast::Stmt::Expr(e) => expr(e, &scoped, globals),
        ast::Stmt::Let { pattern, ty: None, init, else_block: None, .. } => {
            if !expr(init, &scoped, globals) {
                return false;
            }
            match &pattern.kind {
                ast::PatternKind::Wild => true,
                ast::PatternKind::Binding { name, .. } => {
                    globals.insert((NameUse::Binding, name.name.as_str()));
                    scoped.insert(name.name.as_str());
                    true
                }
                _ => false,
            }
        }
        _ => false,
    })
}
fn expr<'a>(e: &'a ast::Expr, locals: &BTreeSet<&str>, globals: &mut BTreeSet<(NameUse, &'a str)>) -> bool {
    match &e.kind {
        A::Int(_) | A::Float(_) | A::Bool(_) | A::Char(_) | A::Unit => true,
        A::Name { name, args } if args.is_empty() => {
            if !locals.contains(name.name.as_str()) {
                globals.insert((NameUse::Constant, name.name.as_str()));
            }
            true
        }
        A::Binary(_, a, b) => expr(a, locals, globals) && expr(b, locals, globals),
        A::Unary(_, a) | A::Field(a, _) => expr(a, locals, globals),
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
            globals.insert((NameUse::Call, &name.name));
            args.iter().all(|a| !a.synthetic && a.name.is_none() && !a.mut_marker && expr(&a.expr, locals, globals))
        }
        _ => false,
    }
}

const CAP: usize = 512;
const BYTES: usize = 32 * 1024;
struct Record {
    declaration: Fp,
    slots: Vec<tir::FuncId>,
    constants: Vec<tir::ConstId>,
    bytes: SharedBytes,
    used: u64,
}
#[derive(Default)]
pub(crate) struct Store {
    entries: tir::FxHashMap<Fp, Record>,
}

struct Remap<'a> {
    map: &'a BTreeMap<usize, tir::FuncId>,
    constants: &'a BTreeMap<usize, tir::ConstId>,
    types: &'a Types,
    valid: bool,
}
impl VisitMut for Remap<'_> {
    fn expr(&mut self, e: &mut tir::Expr) {
        if !rebind_ty(&mut e.ty, self.types) {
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
            K::Const(id) => {
                let Some(&new) = self.constants.get(&id.0) else {
                    self.valid = false;
                    return;
                };
                *id = new;
            }
            K::Binary(_, a, b) if scalar(&a.ty) && scalar(&b.ty) => (),
            K::Unary(_, a) if scalar(&a.ty) => (),
            K::DerefRef(value) if scalar_reference(&value.ty) && scalar(&e.ty) => (),
            K::Unit
            | K::Int(_)
            | K::Float(_)
            | K::Bool(_)
            | K::Char(_)
            | K::Block(_)
            | K::Return(_)
            | K::If(..)
            | K::Local(_)
            | K::Field(..) => (),
            _ => {
                self.valid = false;
                return;
            }
        }
        walk_expr_mut(self, e);
    }
}
impl Store {
    pub fn reuse(&mut self, key: &Key, domain: Fp, declaration: Fp, span: Span, now: u64) -> Option<tir::Function> {
        let r = self.entries.get_mut(&key.digest(domain))?;
        // An ordinary body edit takes the existing body/diagnostic route, even when it restores
        // earlier text; the relocatable copy is only an alternative on a declaration change.
        if r.declaration == declaration
            || r.slots.len() != key.bindings.len()
            || r.constants.len() != key.constants.len()
        {
            return None;
        }
        let d = Decoder::new(&[], span.file);
        let mut f = d.context().anchored(span.file, span.lo).try_read(&r.bytes, tir::Function::decode).ok()?;
        let mapping = r.slots.iter().zip(&key.bindings).map(|(old, &new)| (old.0, new)).collect();
        let constants = r.constants.iter().zip(&key.constants).map(|(old, &new)| (old.0, new)).collect();
        let mut remap = Remap { map: &mapping, constants: &constants, types: &key.types, valid: true };
        remap.block(&mut f.body);
        if !remap.valid
            || !rebind_ty(&mut f.ret, &key.types)
            || f.locals.iter_mut().any(|l| !rebind_ty(&mut l.ty, &key.types))
            || f.span != span
        {
            return None;
        }
        // The serialized body keeps its original slots, but this proof has now been used
        // in the new declaration context. Returning to an earlier declaration context is
        // another declaration edit; do not mistake it for a body-only change.
        r.declaration = declaration;
        r.used = now;
        Some(f)
    }
    pub fn save(&mut self, key: &Key, domain: Fp, declaration: Fp, span: Span, f: &tir::Function, now: u64) {
        let (bytes, covered) = Encoder::new(span.file).anchored(span, |e| f.encode(e));
        if bytes.len() > BYTES || covered.iter().any(|s| s.file != span.file || s.lo < span.lo || s.hi > span.hi) {
            return;
        }
        if self.entries.len() >= CAP {
            self.evict(CAP - 1);
        }
        self.entries.insert(
            key.digest(domain),
            Record {
                declaration,
                slots: key.bindings.clone(),
                constants: key.constants.clone(),
                bytes: SharedBytes::from_vec(bytes),
                used: now,
            },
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
            let declaration = Fp::decode(d)?;
            let n = d.count()?;
            if n > CAP {
                return Err(carrot_ctlib::Error::Malformed("oversized function edge list"));
            }
            let mut slots = Vec::with_capacity(n);
            for _ in 0..n {
                slots.push(tir::FuncId::decode(d)?);
            }
            let n = d.count()?;
            if n > CAP {
                return Err(carrot_ctlib::Error::Malformed("oversized constant edge list"));
            }
            let mut constants = Vec::with_capacity(n);
            for _ in 0..n {
                constants.push(tir::ConstId::decode(d)?);
            }
            let b = d.bytes()?;
            if b.len() > BYTES {
                return Err(carrot_ctlib::Error::Malformed("oversized portable body"));
            }
            entries.insert(
                key,
                Record { declaration, slots, constants, bytes: SharedBytes::from_vec(b.to_vec()), used: 0 },
            );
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
            r.declaration.encode(e);
            r.slots.encode(e);
            r.constants.encode(e);
            e.bytes(r.bytes.as_slice());
        }
    }
}
