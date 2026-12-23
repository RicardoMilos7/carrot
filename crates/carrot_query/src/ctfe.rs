//! Memoize successful interpreter roots, not individual operations. Fingerprint actual typed
//! inputs (including bytes from `embed`) and the bodies that ran, not just syntax text.

use carrot_ctlib::codec::{DResult, Decode, Decoder, Encode, Encoder};
use carrot_ctlib::format::Error;
use carrot_diag::Span;
use carrot_interp::memo::{EvalInput, EvalMemo, EvalSite, Owned};
use carrot_tir::Program;
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Hash = [u8; 32];
type Context = (u128, (String, String), u64, bool, bool, bool);
const MAX_ENTRIES: usize = 512;
const MAX_INPUTS: usize = 256;

#[derive(Default)]
pub(crate) struct Cache {
    context: Option<Context>,
    entries: BTreeMap<EvalSite, Entry>,
}

struct Entry {
    root: Hash,
    functions: Vec<(usize, Hash)>,
    reads: Vec<(usize, Hash)>,
    value: Owned,
}

pub(crate) struct Revision<'a> {
    cache: &'a mut Cache,
    functions: HashMap<usize, Hash>,
    limit: usize,
    pub hits: usize,
    pub misses: usize,
    pub writes: usize,
}

impl Cache {
    pub fn revision(&mut self, shape: u128, opts: carrot_interp::Options, limit: usize) -> Revision<'_> {
        let context = (
            shape,
            (carrot_tir::target::current().triple().to_owned(), carrot_tir::profile::name()),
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
        while self.entries.len() > limit {
            self.entries.pop_last();
        }
        Revision { cache: self, functions: HashMap::new(), limit, hits: 0, misses: 0, writes: 0 }
    }

    pub fn write(&self, e: &mut Encoder) {
        self.context.encode(e);
        e.uint(self.entries.len() as u128);
        for (site, entry) in &self.entries {
            site.encode(e);
            entry.root.encode(e);
            e.bytes(entry.value.as_bytes());
            entry.functions.encode(e);
            entry.reads.encode(e);
        }
    }

    pub fn read(&mut self, d: &mut Decoder) -> DResult<()> {
        let mut new = Self { context: Decode::decode(d)?, ..Self::default() };
        for _ in 0..limited(d, MAX_ENTRIES)? {
            let site = Decode::decode(d)?;
            let root = Decode::decode(d)?;
            let value = Owned::from_bytes(d.bytes()?).ok_or(Error::Malformed("invalid CTFE result"))?;
            let mut functions = Vec::new();
            for _ in 0..limited(d, MAX_INPUTS)? {
                functions.push(Decode::decode(d)?);
            }
            let mut reads = Vec::new();
            for _ in 0..limited(d, MAX_INPUTS)? {
                reads.push(Decode::decode(d)?);
            }
            if new.entries.insert(site, Entry { root, functions, reads, value }).is_some() {
                return Err(Error::Malformed("duplicate CTFE entry"));
            }
        }
        *self = new;
        Ok(())
    }
}

fn limited(d: &mut Decoder, limit: usize) -> DResult<usize> {
    let count = d.count()?;
    if count > limit { Err(Error::Malformed("oversized CTFE memo")) } else { Ok(count) }
}

fn fingerprint(anchor: Span, write: impl FnOnce(&mut Encoder)) -> Hash {
    // Relative positions permit reuse after inserting text before the declaration. Values that
    // embed a real source location include that literal independently of their diagnostic span.
    let mut e = Encoder::new(anchor.file);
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

impl EvalMemo for Revision<'_> {
    fn lookup(
        &mut self,
        input: &EvalInput<'_>,
        read: &dyn Fn(usize) -> Option<Owned>,
    ) -> Option<(carrot_interp::Value, Vec<usize>)> {
        let entry = self.cache.entries.get(&input.site).filter(|entry| {
            root_hash(input) == entry.root
                && entry.reads.iter().all(|&(i, bits)| read(i).is_some_and(|v| value_hash(&v) == bits))
                && entry
                    .functions
                    .iter()
                    .all(|&(i, hash)| function_hash(input.program, i, &mut self.functions) == Some(hash))
        });
        if let Some(entry) = entry {
            self.hits += 1;
            return Some((entry.value.value()?, entry.functions.iter().map(|(i, _)| *i).collect()));
        }
        self.misses += 1;
        None
    }

    fn remember(&mut self, input: &EvalInput<'_>, value: Owned, ran: &BTreeSet<usize>, reads: BTreeMap<usize, Owned>) {
        if self.cache.entries.len() >= self.limit && !self.cache.entries.contains_key(&input.site) {
            return;
        }
        let functions = ran
            .iter()
            .map(|&i| function_hash(input.program, i, &mut self.functions).map(|h| (i, h)))
            .collect::<Option<Vec<_>>>();
        let Some(functions) = functions else { return };
        let reads = reads.into_iter().map(|(i, v)| (i, value_hash(&v))).collect();
        self.cache.entries.insert(input.site, Entry { root: root_hash(input), functions, reads, value });
        self.writes += 1;
    }
}
