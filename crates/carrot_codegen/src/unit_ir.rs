//! Optional cache directly before unit lowering (#2029). The first format is deliberately
//! conservative: shared TIR, source snippets, and inliner inputs invalidate every affected unit.
//! Single-line scalar expressions without external dependencies can change inside an owned body
//! without re-lowering unrelated units.

use crate::{LibraryCode, ObjectCache, Options, partition::Plan};
use carrot_ctlib::codec::{Encode, Encoder};
use carrot_diag::{FileId, SourceMap, Span};
use carrot_sha256::Sha256;
use carrot_tir::{
    Expr, ExprKind, Program, Ty,
    visit::{VisitMut, walk_expr_mut},
};

const MAGIC: &[u8; 8] = b"CTCGUIR3";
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

fn compute(p: &Program, src: &SourceMap, name: &str, o: &Options, plan: &Plan) -> Option<Vec<Key>> {
    let c = o.object_cache.as_ref()?;
    let triple = crate::target_triple().ok()?;
    // Archive and link modes additionally return function/dependency summaries: never skip those.
    if plan.units > MAX_UNITS
        || o.library_code != LibraryCode::Inline
        || o.library
        || o.safety_report.is_some()
        || o.runtime_metrics
    {
        return None;
    }
    let mut shared = Sha256::new();
    let mut private: Vec<_> = (0..plan.units).map(|_| Sha256::new()).collect();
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
    for flags in &o.package_flags {
        part(&mut shared, flags.dir.as_os_str().as_encoded_bytes());
        part(&mut shared, &[u8::from(flags.debug_assertions), u8::from(flags.overflow_checks)]);
    }
    let mut symbols: Vec<_> = o.library_functions.iter().collect();
    symbols.sort_unstable();
    typed(&mut shared, &symbols.len());
    for sym in symbols {
        part(&mut shared, sym.as_bytes());
    }
    typed(&mut shared, &plan.owner);
    typed(&mut shared, &plan.small);
    typed(&mut shared, &plan.local);
    typed(&mut shared, &plan.reach.functions);
    typed(&mut shared, &plan.reach.closures);
    typed(&mut shared, &plan.reach.task_safepoint);
    // Enumerate the inputs: a new field in Program must be accounted for. The precompiled
    // layer identities protect entries not materialized in this invocation. Hash made entries
    // as well, since checking or instantiation may have changed them since they were loaded.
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
    macro_rules! fields { ($($f:expr),+) => { $( typed(&mut shared, $f); )+ }; }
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
                typed(&mut shared, entry);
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
    let mut normalized = Vec::<Span>::new();
    let no_snippets = !o.debug_assertions && o.package_flags.iter().all(|f| !f.debug_assertions);
    let mut count = 0;
    for (i, f) in functions.made() {
        count += 1;
        typed(&mut shared, &i);
        // A small definition can be copied into an optimized caller, and a CTFE result can reach
        // another function. Never hide those definitions from the shared digest. Preserve the full
        // TIR shape, source layout and library effects outside the accepted pure subexpressions.
        if no_snippets
            && let Some(unit) = plan.owner[i]
            && (!o.opt_level.optimized() || !plan.small[i])
            && !evaluated.iter().any(|id| id.0 == i)
            && !src.get(f.span.file).path.starts_with("<std>")
        {
            let mut canonical = f.clone();
            let before = normalized.len();
            typed(&mut private[unit], &i);
            OwnedScalars { src, private: &mut private[unit], normalized: &mut normalized }.block(&mut canonical.body);
            // Frames the successful substitutions distinctly from genuine zero literals.
            typed(&mut shared, &normalized[before..].to_vec());
            typed(&mut shared, &canonical);
        } else {
            typed(&mut shared, f);
        }
    }
    if count != functions.len() && precompiled.is_none() {
        return None;
    }
    normalized.sort_by_key(|s| (s.file.0, s.lo, s.hi));
    // A default argument or a compiler-generated node can reuse source from another checked
    // expression. Coalesce only touching/overlapping spans of printable bytes: all of their
    // owners already hash the original subtrees, and the shared source still retains their width.
    let mut ranges: Vec<Span> = Vec::new();
    for span in normalized {
        if let Some(last) = ranges.last_mut()
            && last.file == span.file
            && span.lo <= last.hi
        {
            last.hi = last.hi.max(span.hi);
        } else {
            ranges.push(span);
        }
    }
    typed(&mut shared, &src.len());
    let mut spans = ranges.iter().peekable();
    for (id, file) in src.iter() {
        part(&mut shared, file.path.as_bytes());
        part(&mut shared, carrot_diag::portable_path(&file.path).as_bytes());
        // The driver obtains embedded std text from the executable whose identity is
        // already in the key; disk std overrides have ordinary file paths.
        if file.path.starts_with("<std>") {
            typed(&mut shared, &file.text.len());
            while spans.next_if(|s| s.file == id).is_some() {}
            continue;
        }
        let bytes = file.text.as_bytes();
        let mut start = 0;
        while let Some(s) = spans.next_if(|s| s.file == id) {
            part(&mut shared, bytes.get(start..s.lo as usize)?);
            typed(&mut shared, &(s.hi - s.lo));
            start = s.hi as usize;
        }
        part(&mut shared, bytes.get(start..)?);
    }
    let digest = shared.finish();
    Some(
        private
            .into_iter()
            .enumerate()
            .map(|(i, mut h)| {
                part(&mut h, &digest);
                typed(&mut h, &i);
                part(&mut h, plan.unit_level(i).spelling().as_bytes());
                h.finish()
            })
            .collect(),
    )
}

/// No global reads, calls, control flow, aggregate layout or references. The containing function
/// alone uses the values of these operators, even though its parameter types and the remainder of
/// its body still participate in shared metadata. The serialization retains overflow/cast types.
fn independent_scalar(e: &Expr) -> bool {
    if !matches!(e.ty, Ty::Int(_) | Ty::Bool) {
        return false;
    }
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Local(_) => true,
        ExprKind::Unary(_, value) | ExprKind::Cast(value) => independent_scalar(value),
        ExprKind::Binary(_, left, right) => independent_scalar(left) && independent_scalar(right),
        _ => false,
    }
}

struct OwnedScalars<'a> {
    src: &'a SourceMap,
    private: &'a mut Sha256,
    normalized: &'a mut Vec<Span>,
}

impl VisitMut for OwnedScalars<'_> {
    fn expr(&mut self, e: &mut Expr) {
        if matches!(e.kind, ExprKind::Int(_) | ExprKind::Bool(_) | ExprKind::Unary(..) | ExprKind::Binary(..) | ExprKind::Cast(_))
            && independent_scalar(e)
            && let Some(raw) = self.src.get(e.span.file).text.get(e.span.lo as usize..e.span.hi as usize)
            && !raw.is_empty()
            // Equal byte length preserves line, Unicode column and source offsets elsewhere. For
            // multiline or Unicode expressions recurse: eligible individual children may still hit.
            && raw.bytes().all(|c| c == b' ' || c.is_ascii_graphic())
        {
            typed(self.private, e);
            part(self.private, raw.as_bytes());
            self.normalized.push(e.span);
            // Hash-only placeholder; the program sent to LLVM is never modified.
            e.kind = ExprKind::Int(0);
        } else {
            walk_expr_mut(self, e);
        }
    }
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
