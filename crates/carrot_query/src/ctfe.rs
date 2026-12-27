//! Memoize successful interpreter roots, not individual operations. Fingerprint actual typed
//! inputs (including bytes from `embed`) and the bodies that ran, not just syntax text.

use carrot_ctlib::codec::{DResult, Decode, Decoder, Encode, Encoder};
use carrot_ctlib::format::Error;
use carrot_diag::Span;
use carrot_interp::memo::{
    EvalInput, EvalMemo, EvalSite, InputState, MAX_INPUTS, MAX_TRACE_BYTES, Owned, Replay, Trace,
};
use carrot_tir::visit::{Visit, walk_expr};
use carrot_tir::{Expr, ExprKind as K, Program, Ty};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Hash = [u8; 32];
type Context = ((String, String, String), u64, bool, bool, bool);
const MAX_ENTRIES: usize = 512;

#[derive(Default)]
pub(crate) struct Cache {
    context: Option<Context>,
    entries: BTreeMap<EvalSite, Entry>,
}

struct Entry {
    shape: u128,
    root: Hash,
    functions: Vec<(usize, Hash)>,
    reads: Vec<(usize, Hash)>,
    /// Lazy initializers whose results this root published. The incoming state has to be Pending
    /// for each one; otherwise this would be a different execution under the CE8 step budget.
    initialized: Vec<(usize, Hash, Owned)>,
    closures: Vec<(usize, Hash)>,
    value: Owned,
}

pub(crate) struct Revision<'a> {
    cache: &'a mut Cache,
    shape: u128,
    functions: HashMap<usize, Hash>,
    closures: HashMap<usize, Hash>,
    initializers: HashMap<usize, Hash>,
    limit: usize,
    pub hits: usize,
    pub misses: usize,
    pub writes: usize,
}

impl Cache {
    pub fn revision(&mut self, shape: u128, opts: carrot_interp::Options, limit: usize) -> Revision<'_> {
        let context = (
            (
                carrot_tir::target::current().triple().to_owned(),
                carrot_tir::profile::name(),
                carrot_tir::package::version(),
            ),
            opts.steps,
            opts.overflow_checks,
            opts.debug_assertions,
            opts.every_const,
        );
        if self.context.as_ref() != Some(&context) {
            self.context = Some(context);
            self.entries.clear();
        }
        let limit = limit.min(MAX_ENTRIES);
        self.trim(limit);
        Revision {
            cache: self,
            shape,
            functions: HashMap::new(),
            closures: HashMap::new(),
            initializers: HashMap::new(),
            limit,
            hits: 0,
            misses: 0,
            writes: 0,
        }
    }

    pub(crate) fn trim(&mut self, limit: usize) {
        while self.entries.len() > limit {
            self.entries.pop_last();
        }
    }

    pub fn write(&self, e: &mut Encoder) {
        self.context.encode(e);
        e.uint(self.entries.len() as u128);
        for (site, entry) in &self.entries {
            site.encode(e);
            entry.shape.encode(e);
            entry.root.encode(e);
            e.bytes(entry.value.as_bytes());
            entry.functions.encode(e);
            entry.reads.encode(e);
            entry.closures.encode(e);
            e.uint(entry.initialized.len() as u128);
            for (id, hash, value) in &entry.initialized {
                id.encode(e);
                hash.encode(e);
                e.bytes(value.as_bytes());
            }
        }
    }

    pub fn read(&mut self, d: &mut Decoder) -> DResult<()> {
        let mut new = Self { context: Decode::decode(d)?, ..Self::default() };
        for _ in 0..limited(d, MAX_ENTRIES)? {
            let site = Decode::decode(d)?;
            let shape = Decode::decode(d)?;
            let root = Decode::decode(d)?;
            let value = Owned::from_bytes(d.bytes()?).ok_or(Error::Malformed("invalid CTFE result"))?;
            let functions = read_hashes(d)?;
            let reads = read_hashes(d)?;
            let closures = read_hashes(d)?;
            let mut initialized = Vec::new();
            let mut bytes = 0;
            for _ in 0..limited(d, MAX_INPUTS - reads.len())? {
                let id = usize::decode(d)?;
                if initialized.last().is_some_and(|(prev, _, _)| *prev >= id)
                    || reads.binary_search_by_key(&id, |(k, _)| *k).is_ok()
                {
                    return Err(Error::Malformed("duplicate CTFE initializer dependency"));
                }
                let hash = Decode::decode(d)?;
                let raw = d.bytes()?;
                if raw.len() > MAX_TRACE_BYTES - bytes {
                    return Err(Error::Malformed("oversized CTFE initializer results"));
                }
                bytes += raw.len();
                let value = Owned::from_bytes(raw).ok_or(Error::Malformed("invalid CTFE initializer result"))?;
                initialized.push((id, hash, value));
            }
            if new.entries.insert(site, Entry { shape, root, functions, reads, initialized, closures, value }).is_some()
            {
                return Err(Error::Malformed("duplicate CTFE entry"));
            }
        }
        *self = new;
        Ok(())
    }
}

fn read_hashes(d: &mut Decoder) -> DResult<Vec<(usize, Hash)>> {
    let count = limited(d, MAX_INPUTS)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let pair: (usize, Hash) = Decode::decode(d)?;
        if out.last().is_some_and(|(prev, _)| *prev >= pair.0) {
            return Err(Error::Malformed("out-of-order CTFE dependency"));
        }
        out.push(pair);
    }
    Ok(out)
}

fn limited(d: &mut Decoder, limit: usize) -> DResult<usize> {
    let count = d.count()?;
    if count > limit { Err(Error::Malformed("oversized CTFE memo")) } else { Ok(count) }
}

fn fingerprint(anchor: Span, write: impl FnOnce(&mut Encoder)) -> Hash {
    // Relative positions permit reuse after inserting text before the declaration. Values that
    // embed a real source location include that literal independently of their diagnostic span.
    let mut e = Encoder::by_content(anchor.file);
    let bytes = e.anchored(anchor, write).0;
    let mut sha = carrot_sha256::Sha256::new();
    sha.update(&bytes);
    sha.finish()
}

fn root_hash(input: &EvalInput<'_>) -> Hash {
    fingerprint(input.expr.span, |e| {
        input.locals.encode(e);
        input.expr.encode(e);
    })
}

fn value_hash(v: &Owned) -> Hash {
    let mut hash = carrot_sha256::Sha256::new();
    hash.update(v.as_bytes());
    hash.finish()
}

fn function_hash(p: &Program, id: usize, hashes: &mut HashMap<usize, Hash>) -> Option<Hash> {
    if let Some(hash) = hashes.get(&id) {
        return Some(*hash);
    }
    let f = p.functions.get(id)?;
    let hash = fingerprint(f.span, |e| {
        f.name.encode(e);
        f.params.encode(e);
        f.ret.encode(e);
        f.code.locals.encode(e);
        f.code.body.encode(e);
    });
    hashes.insert(id, hash);
    Some(hash)
}

fn initializer_hash(p: &Program, id: usize, hashes: &mut HashMap<usize, Hash>) -> Option<Hash> {
    let c = p.consts.get(id)?;
    Some(*hashes.entry(id).or_insert_with(|| fingerprint(c.span, |e| c.encode(e))))
}

fn closure_hash(p: &Program, id: usize, hashes: &mut HashMap<usize, Hash>) -> Option<Hash> {
    let c = p.closures.get(id)?;
    // The function's TIR alone is insufficient: e.g. switching borrow to move changes the
    // meaning of a captured local. Include the capture order, modes, signature, and complete body.
    Some(*hashes.entry(id).or_insert_with(|| fingerprint(c.span, |e| c.encode(e))))
}

/// On a declaration change the old declaration context no longer vouches for layout, fields,
/// drop glue, vtables, method models, or generated code. A narrower positive proof may still
/// establish that the exact TIR we just rehashed reads no such metadata. Every direct callee
/// must itself be in the validated execution receipt; a modelled or unvisited call refuses.
fn independent(input: &EvalInput<'_>, entry: &Entry) -> bool {
    if !entry.closures.is_empty() {
        return false;
    }
    let functions = &entry.functions;
    fn ty(t: &Ty) -> bool {
        match t {
            Ty::Unit | Ty::Never | Ty::Bool | Ty::Char | Ty::Int(_) | Ty::Float(_) => true,
            Ty::Tuple(ts) => ts.iter().all(ty),
            Ty::Array(t, _) => ty(t),
            _ => false,
        }
    }
    struct Proof<'a> {
        ran: &'a [(usize, Hash)],
        ok: bool,
    }
    impl Visit for Proof<'_> {
        fn expr(&mut self, e: &Expr) {
            if !self.ok {
                return;
            }
            self.ok = ty(&e.ty)
                && match &e.kind {
                    K::Call(f, _, _) => self.ran.binary_search_by_key(&f.0, |(id, _)| *id).is_ok(),
                    K::Unit
                    | K::Bool(_)
                    | K::Int(_)
                    | K::Float(_)
                    | K::Char(_)
                    | K::Local(_)
                    | K::Const(_)
                    | K::Block(_)
                    | K::If(..)
                    | K::While(..)
                    | K::Loop(_)
                    | K::ForRange { .. }
                    | K::Labeled(..)
                    | K::Break { .. }
                    | K::Continue(_)
                    | K::Return(_)
                    | K::Assign(..)
                    | K::CompoundAssign(..)
                    | K::Unary(..)
                    | K::Binary(..)
                    | K::Cast(_)
                    | K::Tuple(_)
                    | K::Array(_)
                    | K::ArrayRepeat(..)
                    | K::Field(..)
                    | K::Index(..) => true,
                    _ => false,
                };
            if self.ok {
                walk_expr(self, e);
            }
        }
        fn pat(&mut self, p: &carrot_tir::Pat) {
            self.ok &= matches!(p, carrot_tir::Pat::Wild | carrot_tir::Pat::Binding(..));
        }
    }
    let mut proof = Proof { ran: functions, ok: input.locals.iter().all(|l| ty(&l.ty)) };
    proof.expr(input.expr);
    for &(id, _, _) in &entry.initialized {
        let Some(c) = input.program.consts.get(id) else { return false };
        if !proof.ok || !c.locals.iter().all(|l| ty(&l.ty)) {
            return false;
        }
        proof.expr(&c.value);
    }
    for &(id, _) in functions {
        if !proof.ok {
            return false;
        }
        let Some(f) = input.program.functions.get(id) else { return false };
        if f.symbolic || f.name.starts_with("std.") || !ty(&f.ret) || f.locals.iter().any(|l| !ty(&l.ty)) {
            return false;
        }
        proof.block(&f.body);
    }
    proof.ok
}

impl EvalMemo for Revision<'_> {
    fn lookup(&mut self, input: &EvalInput<'_>, state: &dyn Fn(usize) -> Option<InputState>) -> Option<Replay> {
        let entry = self.cache.entries.get_mut(&input.site).filter(|entry| {
            root_hash(input) == entry.root
                && entry
                    .reads
                    .iter()
                    .all(|&(i, bits)| matches!(state(i), Some(InputState::Done(v)) if value_hash(&v) == bits))
                && entry.initialized.iter().all(|&(i, bits, _)| {
                    matches!(state(i), Some(InputState::Pending))
                        && initializer_hash(input.program, i, &mut self.initializers) == Some(bits)
                })
                && entry
                    .closures
                    .iter()
                    .all(|&(i, bits)| closure_hash(input.program, i, &mut self.closures) == Some(bits))
                && entry
                    .functions
                    .iter()
                    .all(|&(i, hash)| function_hash(input.program, i, &mut self.functions) == Some(hash))
                && (entry.shape == self.shape || independent(input, entry))
        });
        if let Some(entry) = entry {
            let hit = Replay {
                value: entry.value.value()?,
                ran: entry.functions.iter().map(|(i, _)| *i).collect(),
                initialized: entry
                    .initialized
                    .iter()
                    .map(|(id, _, v)| Some((*id, v.value()?)))
                    .collect::<Option<_>>()?,
            };
            entry.shape = self.shape;
            self.hits += 1;
            return Some(hit);
        }
        self.misses += 1;
        None
    }

    fn remember(&mut self, input: &EvalInput<'_>, value: Owned, ran: &BTreeSet<usize>, trace: Trace) {
        if self.cache.entries.len() >= self.limit && !self.cache.entries.contains_key(&input.site) {
            return;
        }
        let functions = ran
            .iter()
            .map(|&i| function_hash(input.program, i, &mut self.functions).map(|h| (i, h)))
            .collect::<Option<Vec<_>>>();
        let Some(functions) = functions else { return };
        let closures = trace
            .closures
            .iter()
            .map(|&i| closure_hash(input.program, i, &mut self.closures).map(|h| (i, h)))
            .collect::<Option<Vec<_>>>();
        let Some(closures) = closures else { return };
        let initialized = trace
            .initialized
            .into_iter()
            .map(|(i, v)| Some((i, initializer_hash(input.program, i, &mut self.initializers)?, v)))
            .collect::<Option<Vec<_>>>();
        let Some(initialized) = initialized else { return };
        let reads = trace.reads.into_iter().map(|(i, v)| (i, value_hash(&v))).collect();
        self.cache.entries.insert(
            input.site,
            Entry { shape: self.shape, root: root_hash(input), functions, reads, initialized, closures, value },
        );
        self.writes += 1;
    }
}
