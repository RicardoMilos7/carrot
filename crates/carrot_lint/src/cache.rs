//! The lint cache (`spec/lint.md`, LN54): the findings of the built-in lints for each module of the entry package,
//! kept beside the compiler's incremental memo (`spec/query.md`, QL13).
//!
//! The cache stores, for every module, a hash of its text, the names it mentions and declares, and the raw findings
//! of the built-in lints. A run re-lints a module only when its text, root flag or a module whose findings can affect
//! it changed. The dependency edges are conservative: a module depends on every module whose declarations it
//! mentions, every module whose implementation mentions one of its types, and every module that mentions one of its
//! private items (for `dead_code` and `borrow_could_own`). The dirty set is the transitive reverse closure over the
//! union of the old and new graphs, so an added or removed name or module cannot leave a stale finding behind.
//!
//! The cache is only an optimization: a missing, damaged or mismatched file is ignored and the lints run in full,
//! and every run applies the configuration and suppression comments to the combined findings and writes them in the
//! same sorted order as a run with no cache.

use crate::mentions::Mentions;
use crate::{Finding, Fix, Input, Lint, NamedFinding, Source};
use carrot_diag::{Diagnostics, FileId, Span};
use carrot_sha256::Sha256;
use carrot_syntax::ast::{Item, Type, TypeKind};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The header of every cache file; a different layout or a damaged file is no cache.
const MAGIC: &[u8; 8] = b"ctlint02";

/// Names the file and the options whose answers it holds beyond the digest in its header.
pub struct Cache<'a> {
    pub path: &'a Path,
    /// What the linter was asked for beyond the module texts and levels (`spec/lint.md`, LN54), such as the
    /// package's edition.
    pub context: &'a str,
}

#[derive(Clone, Default)]
struct Meta {
    /// Every name the module's syntax mentions, including the paths of its `use` declarations.
    mentions: HashSet<String>,
    /// Every name the module declares at module level: items, methods, variants, annotations, and its module name.
    declared: HashSet<String>,
    /// The struct, enum, error enum, interface, and type alias names the module declares.
    types: HashSet<String>,
    /// The receiver types of the module's `impl` blocks and extension methods.
    impl_types: HashSet<String>,
    /// The names of the module's `priv` items, its methods, and its extension methods.
    privs: HashSet<String>,
    /// The names of the module's generic functions and methods, whose findings depend on the types supplied at their
    /// call sites in other modules.
    generics: HashSet<String>,
}

#[derive(Clone)]
struct Entry {
    key: String,
    hash: [u8; 32],
    is_root: bool,
    meta: Meta,
    findings: Vec<Finding>,
}

pub(crate) fn run_cached(input: &Input, cache: Option<&Cache>, custom: Vec<NamedFinding>) -> Diagnostics {
    let Some(cache) = cache else {
        let mut findings = Vec::new();
        crate::collect_findings(input, None, &mut findings);
        return crate::finish_findings(input, findings, custom);
    };
    let digest = header_digest(input, cache.context);
    let raw = std::fs::read(cache.path).ok();
    let decoded = raw.as_deref().and_then(|bytes| decode(bytes, &digest));
    let had_valid_old = decoded.is_some();
    let old_entries: Vec<Entry> = decoded.unwrap_or_default();
    let old_by_key: HashMap<String, Entry> = old_entries.iter().map(|e| (e.key.clone(), e.clone())).collect();

    let mut current: Vec<(String, &Source<'_>, [u8; 32], bool)> = Vec::with_capacity(input.files.len());
    for source in &input.files {
        let key = source.module.join(".");
        let hash = text_hash(&input.sources.get(source.file).text);
        current.push((key, source, hash, source.is_root));
    }
    let current_keys: HashSet<&str> = current.iter().map(|(k, ..)| k.as_str()).collect();

    // Build each module's metadata from the old entry when its text and root flag are the same; otherwise compute it.
    let mut metas: HashMap<String, Meta> = HashMap::new();
    let mut changed: HashSet<String> = HashSet::new();
    for (key, source, hash, is_root) in &current {
        let reusable = old_by_key.get(key).filter(|old| old.hash == *hash && old.is_root == *is_root);
        if had_valid_old {
            if let Some(old) = reusable {
                metas.insert(key.clone(), old.meta.clone());
            } else {
                changed.insert(key.clone());
                metas.insert(key.clone(), meta_of(source));
            }
        } else {
            // No usable cache: every module is dirty and its metadata is made fresh.
            changed.insert(key.clone());
            metas.insert(key.clone(), meta_of(source));
        }
    }
    // A removed module changed the package too: modules that used to depend on it must be checked again.
    for old in &old_entries {
        if !current_keys.contains(old.key.as_str()) {
            changed.insert(old.key.clone());
        }
    }
    let mut dependents: HashMap<String, HashSet<String>> = HashMap::new();
    add_edges(&mut dependents, old_entries.iter().map(|e| (e.key.as_str(), &e.meta)));
    let current_meta: Vec<(&str, &Meta)> = current.iter().map(|(k, ..)| (k.as_str(), &metas[k])).collect();
    add_edges(&mut dependents, current_meta.iter().copied());

    // The dirty set: every module whose findings can be affected by a changed or removed module, over the old and
    // new graphs. Only current modules become active; a removed module's dependents still propagate the change.
    let mut dirty = changed.clone();
    let mut queue: Vec<String> = changed.iter().cloned().collect();
    while let Some(node) = queue.pop() {
        if let Some(deps) = dependents.get(&node) {
            for user in deps {
                if dirty.insert(user.clone()) {
                    queue.push(user.clone());
                }
            }
        }
    }
    let mut active_ids: HashSet<FileId> = HashSet::new();
    for (key, source, ..) in &current {
        if dirty.contains(key) {
            active_ids.insert(source.file);
        }
    }

    let mut fresh: Vec<Finding> = Vec::new();
    if !active_ids.is_empty() {
        crate::collect_findings(input, Some(&active_ids), &mut fresh);
    }
    let mut fresh_by_file: HashMap<FileId, Vec<Finding>> = HashMap::new();
    for finding in fresh {
        fresh_by_file.entry(finding.span.file).or_default().push(finding);
    }

    let mut all: Vec<Finding> = Vec::new();
    let mut entries: Vec<Entry> = Vec::with_capacity(current.len());
    for ((key, source, hash, is_root), meta) in current.iter().zip(current_meta.iter().map(|(_, meta)| *meta)) {
        let file = source.file;
        if active_ids.contains(&file) {
            let findings = fresh_by_file.remove(&file).unwrap_or_default();
            all.extend(findings.iter().cloned());
            entries.push(Entry { key: key.clone(), hash: *hash, is_root: *is_root, meta: meta.clone(), findings });
        } else {
            let old = old_by_key.get(key).expect("a clean module has a cache entry");
            let findings: Vec<Finding> = old.findings.iter().map(|f| remap(f, file)).collect();
            all.extend(findings.iter().cloned());
            entries.push(Entry { key: key.clone(), hash: *hash, is_root: *is_root, meta: meta.clone(), findings });
        }
    }
    // Any finding whose span is outside the package's entry files cannot come from a module; keep it rather than
    // silently dropping it if a future lint produces one.
    for (_, leftover) in fresh_by_file {
        all.extend(leftover);
    }

    let diagnostics = crate::finish_findings(input, all, custom);
    // Write the new cache when it differs from what was there. Failure is not an error.
    let bytes = encode(&digest, &entries);
    if raw.as_deref() != Some(bytes.as_slice()) {
        let _ =
            carrot_sema::library::store(cache.path, |staged| std::fs::write(staged, &bytes).map_err(|e| e.to_string()));
    }
    diagnostics
}

fn remap(finding: &Finding, file: FileId) -> Finding {
    let mut out = finding.clone();
    out.span.file = file;
    for fix in &mut out.fixes {
        fix.span.file = file;
    }
    out
}

fn text_hash(text: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hasher.finish()
}

fn header_digest(input: &Input, context: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"carrot-lint-cache-v2\0");
    hasher.update(carrot_sema::library::compiler_identity().as_bytes());
    hasher.update(b"\0");
    hasher.update(context.as_bytes());
    hasher.update(b"\0");
    for lint in Lint::ALL {
        hasher.update(&[input.config.level(*lint) as u8]);
    }
    let entry_ids: HashSet<FileId> = input.files.iter().map(|s| s.file).collect();
    for (id, file) in input.sources.iter() {
        if !entry_ids.contains(&id) {
            hasher.update(b"dep\0");
            hasher.update(file.path.as_bytes());
            hasher.update(b"\0");
            hasher.update(file.text.as_bytes());
            hasher.update(b"\0");
        }
    }
    hasher.finish()
}

/// Adds `u -> v` when `u`'s findings can depend on `v`. The map is keyed by the depended-on module so a dirty set
/// can walk the reverse edges.
fn add_edges<'a>(out: &mut HashMap<String, HashSet<String>>, nodes: impl IntoIterator<Item = (&'a str, &'a Meta)>) {
    let nodes: Vec<(&str, &Meta)> = nodes.into_iter().collect();
    for (i, (u, um)) in nodes.iter().enumerate() {
        for (j, (v, vm)) in nodes.iter().enumerate() {
            if i == j {
                continue;
            }
            let depends = intersects(&um.mentions, &vm.declared)
                || intersects(&um.types, &vm.impl_types)
                || intersects(&vm.mentions, &um.privs)
                || intersects(&vm.mentions, &um.generics);
            if depends {
                // u depends on v; if v changes, u is dirty.
                out.entry((*v).to_string()).or_default().insert((*u).to_string());
            }
        }
    }
}

fn intersects(a: &HashSet<String>, b: &HashSet<String>) -> bool {
    if a.len() > b.len() {
        return b.iter().any(|x| a.contains(x));
    }
    a.iter().any(|x| b.contains(x))
}

fn meta_of(source: &Source) -> Meta {
    let mut meta = Meta::default();
    let file = source.ast;
    if let Some(last) = source.module.last() {
        meta.declared.insert(last.clone());
    }
    {
        let mut mentions = Mentions::default();
        for item in &file.items {
            mentions.item(item);
        }
        mentions.runners(file);
        for u in &file.uses {
            for id in u.path.iter().chain(&u.items).chain(u.alias.iter()) {
                mentions.names.insert(id.name.clone());
            }
        }
        meta.mentions = mentions.names;
    }
    for item in &file.items {
        match item {
            Item::Fn(f) => {
                meta.declared.insert(f.name.name.clone());
                if !f.generics.is_empty() || !f.where_clause.is_empty() {
                    meta.generics.insert(f.name.name.clone());
                }
                if f.is_priv {
                    meta.privs.insert(f.name.name.clone());
                }
            }
            Item::Extension(x) => {
                meta.declared.insert(x.func.name.name.clone());
                if let Some(t) = type_name(&x.recv) {
                    meta.impl_types.insert(t);
                }
                if !x.func.generics.is_empty() || type_has_args(&x.recv) {
                    meta.generics.insert(x.func.name.name.clone());
                }
                if x.func.is_priv {
                    meta.privs.insert(x.func.name.name.clone());
                }
            }
            Item::Const(c) => {
                meta.declared.insert(c.name.name.clone());
                if c.is_priv {
                    meta.privs.insert(c.name.name.clone());
                }
            }
            Item::Struct(s) => {
                meta.declared.insert(s.name.name.clone());
                meta.types.insert(s.name.name.clone());
                if s.is_priv {
                    meta.privs.insert(s.name.name.clone());
                }
            }
            Item::Enum(e) => {
                meta.declared.insert(e.name.name.clone());
                meta.types.insert(e.name.name.clone());
                for v in &e.variants {
                    meta.declared.insert(v.name.name.clone());
                }
                if e.is_priv {
                    meta.privs.insert(e.name.name.clone());
                }
            }
            Item::ErrorEnum(e) => {
                meta.declared.insert(e.name.name.clone());
                meta.types.insert(e.name.name.clone());
                for v in &e.variants {
                    meta.declared.insert(v.name.name.clone());
                }
                if e.is_priv {
                    meta.privs.insert(e.name.name.clone());
                }
            }
            Item::TypeAlias(t) => {
                meta.declared.insert(t.name.name.clone());
                meta.types.insert(t.name.name.clone());
                if t.is_priv {
                    meta.privs.insert(t.name.name.clone());
                }
            }
            Item::Impl(b) => {
                if let Some(t) = type_name(&b.ty) {
                    meta.impl_types.insert(t);
                }
                let impl_generic = type_has_args(&b.ty)
                    || b.interface.as_ref().is_some_and(type_has_args)
                    || !b.where_clause.is_empty();
                for m in &b.methods {
                    meta.declared.insert(m.name.name.clone());
                    if impl_generic || !m.generics.is_empty() || !m.where_clause.is_empty() {
                        meta.generics.insert(m.name.name.clone());
                    }
                    if m.is_priv {
                        meta.privs.insert(m.name.name.clone());
                    }
                }
            }
            Item::Interface(i) => {
                meta.declared.insert(i.name.name.clone());
                meta.types.insert(i.name.name.clone());
                for m in &i.methods {
                    meta.declared.insert(m.decl.name.name.clone());
                }
                for a in &i.associated {
                    meta.declared.insert(a.name.name.clone());
                }
                if i.is_priv {
                    meta.privs.insert(i.name.name.clone());
                }
            }
            Item::Extern(x) => {
                for d in &x.decls {
                    meta.declared.insert(d.name.name.clone());
                }
            }
            Item::ExternFn(x) => {
                meta.declared.insert(x.decl.name.name.clone());
            }
            Item::Annotation(a) => {
                meta.declared.insert(a.name.name.clone());
            }
            Item::ConstAssert(_) => {}
        }
    }
    meta
}

fn type_name(t: &Type) -> Option<String> {
    match &t.kind {
        TypeKind::Path(segments) => segments.last().map(|s| s.name.name.clone()),
        TypeKind::Ref { ty, .. }
        | TypeKind::Slice(ty)
        | TypeKind::Array(ty, _)
        | TypeKind::Any(ty)
        | TypeKind::Impl(ty) => type_name(ty),
        _ => None,
    }
}

fn type_has_args(t: &Type) -> bool {
    match &t.kind {
        TypeKind::Path(segments) => segments.iter().any(|s| !s.args.is_empty() || s.args.iter().any(type_has_args)),
        TypeKind::Ref { ty, .. }
        | TypeKind::Slice(ty)
        | TypeKind::Array(ty, _)
        | TypeKind::Any(ty)
        | TypeKind::Impl(ty) => type_has_args(ty),
        TypeKind::Tuple(ts) => ts.iter().any(type_has_args),
        TypeKind::Fn { params, ret, .. } => {
            params.iter().any(type_has_args) || ret.as_deref().is_some_and(type_has_args)
        }
        _ => false,
    }
}

// ----- encoding ---------------------------------------------------------------------------------------------------

fn encode(digest: &[u8; 32], entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(digest);
    put_u32(&mut out, entries.len() as u32);
    for e in entries {
        put_str(&mut out, &e.key);
        out.extend_from_slice(&e.hash);
        out.push(u8::from(e.is_root));
        put_set(&mut out, &e.meta.mentions);
        put_set(&mut out, &e.meta.declared);
        put_set(&mut out, &e.meta.types);
        put_set(&mut out, &e.meta.impl_types);
        put_set(&mut out, &e.meta.privs);
        put_set(&mut out, &e.meta.generics);
        put_u32(&mut out, e.findings.len() as u32);
        for f in &e.findings {
            put_str(&mut out, f.lint.code());
            put_u32(&mut out, f.span.lo);
            put_u32(&mut out, f.span.hi);
            put_str(&mut out, &f.message);
            put_u32(&mut out, f.notes.len() as u32);
            for note in &f.notes {
                put_str(&mut out, note);
            }
            put_u32(&mut out, f.fixes.len() as u32);
            for fix in &f.fixes {
                put_u32(&mut out, fix.span.lo);
                put_u32(&mut out, fix.span.hi);
                put_str(&mut out, &fix.replacement);
                put_str(&mut out, &fix.message);
            }
        }
    }
    out
}

fn decode(bytes: &[u8], digest: &[u8; 32]) -> Option<Vec<Entry>> {
    let mut r = Reader { bytes, pos: 0 };
    if r.take(8)? != MAGIC || r.take(32)? != digest {
        return None;
    }
    let count = r.count(1_000_000)?;
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let key = r.string()?;
        let hash = r.hash()?;
        let is_root = r.bool()?;
        let meta = Meta {
            mentions: r.set()?,
            declared: r.set()?,
            types: r.set()?,
            impl_types: r.set()?,
            privs: r.set()?,
            generics: r.set()?,
        };
        let finding_count = r.count(1_000_000)?;
        let mut findings = Vec::with_capacity(finding_count);
        for _ in 0..finding_count {
            let code = r.string()?;
            let lint = Lint::from_code(&code).or_else(|| Lint::from_name(&code))?;
            let lo = r.u32()?;
            let hi = r.u32()?;
            let message = r.string()?;
            let note_count = r.count(1_000_000)?;
            let mut notes = Vec::with_capacity(note_count);
            for _ in 0..note_count {
                notes.push(r.string()?);
            }
            let fix_count = r.count(1_000_000)?;
            let mut fixes = Vec::with_capacity(fix_count);
            for _ in 0..fix_count {
                let lo = r.u32()?;
                let hi = r.u32()?;
                let replacement = r.string()?;
                let message = r.string()?;
                fixes.push(Fix { span: Span::new(FileId(0), lo, hi), replacement, message });
            }
            findings.push(Finding { lint, span: Span::new(FileId(0), lo, hi), message, notes, fixes });
        }
        entries.push(Entry { key, hash, is_root, meta, findings });
    }
    (r.pos == bytes.len()).then_some(entries)
}

fn put_u32(out: &mut Vec<u8>, n: u32) {
    out.extend_from_slice(&n.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn put_set(out: &mut Vec<u8>, set: &HashSet<String>) {
    let mut names: Vec<&str> = set.iter().map(String::as_str).collect();
    names.sort_unstable();
    put_u32(out, names.len() as u32);
    for name in names {
        put_str(out, name);
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn bool(&mut self) -> Option<bool> {
        match self.take(1)?[0] {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    fn count(&mut self, limit: usize) -> Option<usize> {
        let n = self.u32()? as usize;
        (n <= limit && n <= self.bytes.len().saturating_sub(self.pos)).then_some(n)
    }

    fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        let bytes = self.take(len)?;
        Some(std::str::from_utf8(bytes).ok()?.to_string())
    }

    fn hash(&mut self) -> Option<[u8; 32]> {
        self.take(32)?.try_into().ok()
    }

    fn set(&mut self) -> Option<HashSet<String>> {
        let n = self.count(1_000_000)?;
        let mut set = HashSet::with_capacity(n);
        for _ in 0..n {
            set.insert(self.string()?);
        }
        Some(set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(key: &str, hash: [u8; 32], root: bool) -> Entry {
        let mut meta = Meta::default();
        meta.mentions.insert("call".to_string());
        meta.declared.insert("Thing".to_string());
        meta.types.insert("Thing".to_string());
        Entry {
            key: key.to_string(),
            hash,
            is_root: root,
            meta,
            findings: vec![
                Finding::new(Lint::UnusedVariables, Span::new(FileId(7), 4, 9), "unused variable `x`")
                    .note("prefix with `_`")
                    .fix(Span::new(FileId(7), 4, 4), "prefix", "_"),
            ],
        }
    }

    #[test]
    fn a_cache_round_trips_and_rejects_damage() {
        let digest = [9u8; 32];
        let entries = vec![entry("a", [1; 32], false), entry("b", [2; 32], true)];
        let bytes = encode(&digest, &entries);
        let decoded = decode(&bytes, &digest).expect("the cache decodes");
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].key, "a");
        assert_eq!(decoded[0].findings[0].lint, Lint::UnusedVariables);
        assert_eq!(decoded[0].findings[0].span, Span::new(FileId(0), 4, 9));
        assert_eq!(decoded[0].findings[0].fixes[0].replacement, "_");
        assert!(decoded[1].meta.types.contains("Thing"));
        assert!(decode(&bytes, &[8u8; 32]).is_none(), "a digest mismatch is no cache");
        assert!(decode(&bytes[..bytes.len() - 1], &digest).is_none(), "a truncated file is no cache");
        let mut flipped = bytes.clone();
        flipped[20] ^= 1;
        assert!(decode(&flipped, &digest).is_none(), "a damaged file is no cache");
    }

    #[test]
    fn a_changed_module_dirties_its_dependents_and_users_of_its_private_items() {
        let mut a = Meta::default();
        a.declared.insert("helper".to_string());
        a.privs.insert("secret".to_string());
        a.types.insert("Shape".to_string());
        let mut b = Meta::default();
        b.mentions.insert("helper".to_string());
        let mut c = Meta::default();
        c.mentions.insert("secret".to_string());
        let mut d = Meta::default();
        d.mentions.insert("other".to_string());
        let nodes: Vec<(&str, &Meta)> = vec![("a", &a), ("b", &b), ("c", &c), ("d", &d)];
        let mut deps = HashMap::new();
        add_edges(&mut deps, nodes);
        // b depends on a (mentions helper); a depends on c (c mentions a's private secret).
        assert!(deps.get("a").is_some_and(|users| users.contains("b")));
        assert!(deps.get("c").is_some_and(|users| users.contains("a")));
        assert!(!deps.values().any(|users| users.contains("d")), "an unrelated module stays clean");
    }
}
