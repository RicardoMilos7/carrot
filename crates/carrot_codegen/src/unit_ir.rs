//! Lowered-unit cache (#2029). Every function contributes a caller-visible declaration
//! fingerprint; a body belongs to its owning unit, unless codegen may import or inline it.
//! LLVM always emits a complete module per unit, never a partial function object.

use crate::{LibraryCode, ObjectCache, Options, partition::Plan};
use carrot_ctlib::codec::{Encode, Encoder};
use carrot_diag::{FileId, SourceMap, Span};
use carrot_sha256::Sha256;
use carrot_tir::{Function, Program};

const MAGIC: &[u8; 8] = b"CTCGUIR4";
const MAX_UNITS: usize = 16;
const MAX_BYTES: usize = 8 * 1024 * 1024;
type Key = [u8; 32];

fn part(h: &mut Sha256, b: &[u8]) {
    h.update(&(b.len() as u64).to_le_bytes());
    h.update(b);
}

fn typed<T: Encode + ?Sized>(h: &mut Sha256, v: &T) {
    part(h, &Encoder::encode(FileId(0), v));
}

/// The partition is already fixed. Compute the common and all unit-specific inputs once,
/// on the planning thread, before workers can materialize lazy entries.
pub(crate) fn keys(p: &Program, src: &SourceMap, name: &str, o: &Options, plan: &Plan) -> Option<Vec<Key>> {
    if std::env::var_os("CARROT_UNIT_IR_CACHE").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return None;
    }
    compute(p, src, name, o, plan)
}

/// Hash an item and collect *every* source interval in its deterministic encoding. The
/// CTLIB encoder tracks spans in nested closures, default arguments and lazy bodies too.
/// File IDs are real compiler IDs; the sentinel only tells the encoder not to rebase offsets.
fn with_sources<T: Encode + ?Sized>(h: &mut Sha256, out: &mut SourceReads, value: &T) {
    if !out.snippets {
        typed(h, value);
        return;
    }
    const SENTINEL: FileId = FileId(u32::MAX);
    let anchor = Span::new(SENTINEL, 0, 0);
    let (bytes, spans) = Encoder::new(SENTINEL).anchored(anchor, |e| value.encode(e));
    part(h, &bytes);
    out.covered.extend(spans.into_iter().filter(|s| s.file != SENTINEL));
}

struct SourceReads {
    snippets: bool,
    covered: Vec<Span>,
}

impl SourceReads {
    fn new(snippets: bool) -> Self {
        Self { snippets, covered: Vec::new() }
    }

    /// The panic reporter sees the entire line, not just the expression. Merge overlapping
    /// intervals before hashing so code spanning several functions or files stays linear.
    fn finish(mut self, h: &mut Sha256, src: &SourceMap) -> Option<()> {
        self.covered.sort_unstable_by_key(|s| (s.file.0, s.lo, s.hi));
        let mut ranges: Vec<(FileId, usize, usize)> = Vec::new();
        for s in self.covered {
            if s.file.0 as usize >= src.len() {
                return None;
            }
            let file = src.get(s.file);
            if file.path.starts_with("<std>") {
                continue;
            }
            let (lo, hi) = (s.lo as usize, s.hi as usize);
            if lo > hi || hi > file.text.len() || !file.text.is_char_boundary(lo) || !file.text.is_char_boundary(hi) {
                return None;
            }
            let (start, _) = file.line_byte_range(file.line_col(s.lo).0);
            let (end, _) = file.line_byte_range(file.line_col(s.hi).0.saturating_add(1));
            if let Some((id, _, prev)) = ranges.last_mut()
                && *id == s.file
                && start <= *prev
            {
                *prev = (*prev).max(end);
            } else {
                ranges.push((s.file, start, end));
            }
        }
        typed(h, &ranges.len());
        for (id, start, end) in ranges {
            typed(h, &id);
            typed(h, &start);
            part(h, src.get(id).text.as_bytes().get(start..end)?);
        }
        Some(())
    }
}

/// Any lowering operation may ask for the file/line/Unicode column of a TIR byte offset.
/// The location map is identical iff the length, LF byte positions and UTF-8 continuation
/// byte positions are identical. Its digest is shared; printable source is not. Embedded
/// std source comes from the executable whose identity is already in the key.
fn source_map(shared: &mut Sha256, src: &SourceMap, snippets: bool) {
    typed(shared, &src.len());
    for (_, file) in src.iter() {
        part(shared, file.path.as_bytes());
        part(shared, carrot_diag::portable_path(&file.path).as_bytes());
        typed(shared, &file.text.len());
        if file.path.starts_with("<std>") {
            continue;
        }
        let mut locations = Sha256::new();
        for (i, &byte) in file.text.as_bytes().iter().enumerate() {
            if byte == b'\n' || byte & 0xc0 == 0x80 {
                locations.update(&(i as u64).to_le_bytes());
                locations.update(&[u8::from(byte == b'\n')]);
            }
        }
        part(shared, &locations.finish());
        // Generated zero spans (which are deliberately omitted by the codec) locate line one.
        if snippets {
            part(shared, file.text.lines().next().unwrap_or("").as_bytes());
        }
    }
}

/// Every declaration a different unit may call, including reference-parameter lowering.
/// The remaining code and ownership facts are serialized into the body's consumer(s).
fn declaration(h: &mut Sha256, f: &Function) {
    let Function {
        name,
        span,
        params,
        ret,
        ret_origins,
        symbolic,
        exported,
        internal,
        body_checked,
        memory_checked,
        no_const_conds,
        code: _,
        memory: _,
    } = f;
    typed(h, name);
    typed(h, &span.file);
    typed(h, params);
    typed(h, ret);
    typed(h, ret_origins);
    part(
        h,
        &[
            *symbolic as u8,
            *exported as u8,
            *internal as u8,
            *body_checked as u8,
            *memory_checked as u8,
            *no_const_conds as u8,
        ],
    );
    for p in params {
        let local = &f.locals[p.0];
        typed(h, &local.ty);
        part(h, &[local.by_ref as u8, local.ref_param as u8, local.mutable as u8]);
        typed(h, &local.kind);
    }
}

fn compute(p: &Program, src: &SourceMap, name: &str, o: &Options, plan: &Plan) -> Option<Vec<Key>> {
    let c = o.object_cache.as_ref()?;
    let triple = crate::target_triple().ok()?;
    if plan.units > MAX_UNITS
        || o.library_code != LibraryCode::Inline
        || o.library
        || o.safety_report.is_some()
        || o.runtime_metrics
    {
        return None;
    }
    let snippets = o.debug_assertions || o.package_flags.iter().any(|f| f.debug_assertions);
    let mut shared = Sha256::new();
    let mut common = SourceReads::new(snippets);
    let mut private: Vec<_> = (0..plan.units).map(|_| (Sha256::new(), SourceReads::new(snippets))).collect();
    part(&mut shared, MAGIC);
    for s in [
        &c.identity[..],
        name,
        triple.as_str().to_str().ok()?,
        carrot_tir::target::current().triple(),
        o.opt_level.spelling(),
        o.target_cpu.spelling(),
        &plan.prefix,
    ] {
        part(&mut shared, s.as_bytes());
    }
    part(
        &mut shared,
        &[u8::from(o.debug_assertions), u8::from(o.overflow_checks), u8::from(o.profile_alloc), u8::from(o.cold_units)],
    );
    typed(&mut shared, &o.package_flags.len());
    for f in &o.package_flags {
        part(&mut shared, f.dir.as_os_str().as_encoded_bytes());
        part(&mut shared, &[u8::from(f.debug_assertions), u8::from(f.overflow_checks)]);
    }
    let mut symbols: Vec<_> = o.library_functions.iter().collect();
    symbols.sort_unstable();
    typed(&mut shared, &symbols.len());
    for s in symbols {
        part(&mut shared, s.as_bytes());
    }
    typed(&mut shared, &plan.owner);
    typed(&mut shared, &plan.small);
    typed(&mut shared, &plan.local);
    typed(&mut shared, &plan.reach.functions);
    typed(&mut shared, &plan.reach.closures);
    typed(&mut shared, &plan.reach.task_safepoint);
    let Program {
        functions,
        closures,
        consts,
        structs,
        enums,
        signatures,
        externs,
        main,
        tests,
        test_hooks,
        no_mutate_funcs,
        benches,
        fuzzes,
        fuzz_target,
        static_init,
        any_ifaces,
        any_vtables,
        any_type_ids,
        build_inputs,
        allocator_fns,
        global_alloc_ty,
        precompiled,
        evaluated,
        bundled_consts,
        extra_consts,
    } = p;
    macro_rules! fields { ($($f:expr),+) => { $( with_sources(&mut shared, &mut common, $f); )+ }; }
    fields!(
        closures,
        consts,
        externs,
        main,
        tests,
        test_hooks,
        no_mutate_funcs,
        benches,
        fuzzes,
        fuzz_target,
        static_init,
        any_ifaces,
        any_vtables,
        any_type_ids,
        build_inputs,
        allocator_fns,
        global_alloc_ty,
        precompiled,
        evaluated,
        bundled_consts,
        extra_consts
    );
    macro_rules! table {
        ($t:expr) => {{
            typed(&mut shared, &$t.len());
            typed(&mut shared, &$t.made().count());
            let mut count = 0;
            for (i, entry) in $t.made() {
                typed(&mut shared, &i);
                with_sources(&mut shared, &mut common, entry);
                count += 1;
            }
            if count != $t.len() && precompiled.is_none() {
                return None;
            }
        }};
    }
    table!(structs);
    table!(enums);
    table!(signatures);
    typed(&mut shared, &functions.len());
    typed(&mut shared, &functions.made().count());
    let mut count = 0;
    for (i, f) in functions.made() {
        count += 1;
        typed(&mut shared, &i);
        // Any inlinable definition may also be consumed by another unit. Constants, closures,
        // static initialization, generic substitutions, compiler-generated and archive-owned
        // definitions remain on the common side unless ownership is unambiguous. Reachability,
        // signatures, layouts, vtables and inliner eligibility always enter the common proof.
        if let Some(unit) = plan.owner[i]
            && !f.exported
            && !f.symbolic
            && !f.internal
            && (!o.opt_level.optimized() || !plan.small[i])
            && !p.evaluated.iter().any(|id| id.0 == i)
            && p.precompiled.as_ref().is_none_or(|p| p.owner(i).is_none())
            && !src.get(f.span.file).path.starts_with("<std>")
        {
            declaration(&mut shared, f);
            let (hash, reads) = &mut private[unit];
            typed(hash, &i);
            with_sources(hash, reads, f);
        } else {
            with_sources(&mut shared, &mut common, f);
        }
    }
    if count != functions.len() && precompiled.is_none() {
        return None;
    }
    source_map(&mut shared, src, snippets);
    common.finish(&mut shared, src)?;
    let digest = shared.finish();
    private
        .into_iter()
        .enumerate()
        .map(|(i, (mut h, reads))| {
            reads.finish(&mut h, src)?;
            part(&mut h, &digest);
            typed(&mut h, &i);
            part(&mut h, plan.unit_level(i).spelling().as_bytes());
            Some(h.finish())
        })
        .collect()
}

fn entry(c: &ObjectCache, index: usize) -> std::path::PathBuf {
    c.dir.join(format!("lowered-{index}.cgu"))
}

const OBJECT_MAGIC: &[u8; 8] = b"CTCGUOBJ";

fn object_receipt(c: &ObjectCache, index: usize) -> std::path::PathBuf {
    c.dir.join(format!("lowered-{index}.object-key"))
}

/// Only accept the canonical ASCII keys the TG11 object cache produces. Never interpret
/// cache payloads as paths, even when their record checksum is internally consistent.
fn canonical_object_key(bytes: &[u8]) -> Option<&str> {
    (bytes.len() == 64 && bytes.iter().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b)))
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
}

pub(crate) fn fetch_object(c: &ObjectCache, index: usize, key: &Key, output: &std::path::Path) -> Option<String> {
    let bytes = crate::cache_record::read(&object_receipt(c, index), OBJECT_MAGIC, 64, key)?;
    let original = canonical_object_key(&bytes)?;
    c.fetch(original, output).then(|| original.to_owned())
}

pub(crate) fn record_object(c: &ObjectCache, index: usize, key: &Key, original: &str) {
    if canonical_object_key(original.as_bytes()).is_some() {
        crate::cache_record::write(&object_receipt(c, index), OBJECT_MAGIC, 64, key, original.as_bytes());
    }
}

/// A malformed or truncated cache entry is not LLVM input. Only read fixed-size headers
/// and bounded payloads from ordinary files. The digest covers the key together with the bytes.
pub(crate) fn read(c: &ObjectCache, index: usize, key: &Key) -> Option<Vec<u8>> {
    crate::cache_record::read(&entry(c, index), MAGIC, MAX_BYTES, key)
}

pub(crate) fn write(c: &ObjectCache, index: usize, key: &Key, b: &[u8]) {
    crate::cache_record::write(&entry(c, index), MAGIC, MAX_BYTES, key, b);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fast_receipts_only_resolve_an_exact_existing_object() {
        let c = ObjectCache {
            dir: std::env::temp_dir().join(format!("carrot-unit-ir-receipt-test-{}", std::process::id())),
            identity: "compiler".into(),
        };
        let key = [47; 32];
        let object = "a".repeat(64);
        let output = c.dir.join("program.o");
        record_object(&c, 1, &key, &object);
        assert!(fetch_object(&c, 1, &key, &output).is_none());
        std::fs::write(c.dir.join(format!("{object}.o")), b"object").unwrap();
        assert_eq!(fetch_object(&c, 1, &key, &output).as_deref(), Some(object.as_str()));
        assert_eq!(std::fs::read(&output).unwrap(), b"object");
        assert!(fetch_object(&c, 1, &[46; 32], &output).is_none());
        crate::cache_record::write(&object_receipt(&c, 1), OBJECT_MAGIC, 64, &key, &[b'/'; 64]);
        assert!(fetch_object(&c, 1, &key, &output).is_none());
        let _ = std::fs::remove_dir_all(&c.dir);
    }

    #[test]
    fn only_a_complete_matching_bounded_entry_reaches_llvm() {
        let c = ObjectCache {
            dir: std::env::temp_dir().join(format!("carrot-unit-ir-test-{}", std::process::id())),
            identity: "compiler".into(),
        };
        let key = [47; 32];
        write(&c, 1, &key, b"bitcode");
        assert_eq!(read(&c, 1, &key).as_deref(), Some(&b"bitcode"[..]));
        assert!(read(&c, 1, &[46; 32]).is_none());
        let path = entry(&c, 1);
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, &bytes).unwrap();
        assert!(read(&c, 1, &key).is_none());
        std::fs::write(&path, &bytes[..68]).unwrap();
        assert!(read(&c, 1, &key).is_none());
        std::fs::File::create(&path).unwrap().set_len((MAX_BYTES + 73) as u64).unwrap();
        assert!(read(&c, 1, &key).is_none());
        let _ = std::fs::remove_dir_all(&c.dir);
    }
}
