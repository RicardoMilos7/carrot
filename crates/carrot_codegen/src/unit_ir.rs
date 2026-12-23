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
use std::{
    io::{Read, Write},
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

const MAGIC: &[u8; 8] = b"CTCGUIR2";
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
    if plan.units > MAX_UNITS || o.library_code != LibraryCode::Inline || o.library {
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

/// A malformed or truncated cache entry is not LLVM input. Only read fixed-size headers
/// and bounded payloads from ordinary files. The digest covers the key together with the bytes.
pub(crate) fn read(c: &ObjectCache, index: usize, key: &Key) -> Option<Vec<u8>> {
    read_path(&entry(c, index), key)
}

fn read_path(path: &Path, key: &Key) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(path).ok()?;
    let meta = f.metadata().ok()?;
    const HEADER: usize = 8 + 32 + 32;
    if !meta.is_file() || meta.len() <= HEADER as u64 || meta.len() > (HEADER + MAX_BYTES) as u64 {
        return None;
    }
    let mut header = [0; HEADER];
    f.read_exact(&mut header).ok()?;
    if &header[..8] != MAGIC || &header[8..40] != key {
        return None;
    }
    let mut b = Vec::with_capacity(meta.len() as usize - HEADER);
    f.take((MAX_BYTES + 1) as u64).read_to_end(&mut b).ok()?;
    let mut h = Sha256::new();
    h.update(key);
    h.update(&b);
    (b.len() == meta.len() as usize - HEADER && h.finish()[..] == header[40..]).then_some(b)
}

pub(crate) fn write(c: &ObjectCache, index: usize, key: &Key, b: &[u8]) {
    static SERIAL: AtomicUsize = AtomicUsize::new(0);
    if b.is_empty() || b.len() > MAX_BYTES || std::fs::create_dir_all(&c.dir).is_err() {
        return;
    }
    let name = entry(c, index);
    let tmp = name.with_extension(format!("tmp-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::Relaxed)));
    let result = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
        let mut h = Sha256::new();
        h.update(key);
        h.update(b);
        for part in [&MAGIC[..], key, &h.finish(), b] {
            f.write_all(part)?;
        }
        drop(f);
        std::fs::rename(&tmp, &name)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
