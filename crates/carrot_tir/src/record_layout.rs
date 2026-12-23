//! Storage order is not declaration order. The latter remains visible to evaluation, reflection,
//! comparisons, pattern matching and destruction. The backend supplies real target sizes and
//! alignments; the interpreter and the archive ABI predictor use the same ordering policy.
use crate::{Program, StructDef, Ty};
use std::cmp::Reverse;

/// Maps physical indices to declaration indices. Keep an existing layout on a tie, unless a
/// non-null owning pointer can replace a surrounding discriminant without increasing the size.
pub fn field_order(record: &StructDef, sizes: &[(u64, u64)]) -> Vec<usize> {
    let declared: Vec<usize> = (0..sizes.len()).collect();
    if record.repr_c || record.is_union || record.packed.is_some() || record.lang.is_some() || sizes.len() < 2 {
        return declared;
    }
    let niche = |i: usize| matches!(&record.fields[i].ty, Ty::Heap(_, alloc) if alloc.allocator_ty().is_none());
    let bytes = |order: &[usize]| {
        let mut end = 0u64;
        let mut max_align = 1u64;
        for &i in order {
            let (n, align) = sizes[i];
            let align = align.max(1);
            max_align = max_align.max(align);
            end = end.div_ceil(align).saturating_mul(align).saturating_add(n);
        }
        end.div_ceil(max_align).saturating_mul(max_align)
    };
    let score = |order: &[usize]| (bytes(order), !niche(order[0]));
    let mut compact = declared.clone();
    compact.sort_by_key(|&i| (Reverse(sizes[i].1), !niche(i), Reverse(sizes[i].0), i));
    let mut best = if score(&compact) < score(&declared) { compact } else { declared };
    // This second candidate covers e.g. a pointer-sized owner alongside a wider-aligned vector.
    // Never trade a larger record for a hypothetical smaller surrounding Option.
    if sizes.iter().enumerate().any(|(i, _)| niche(i)) && !niche(best[0]) {
        let mut headed = best.clone();
        headed.sort_by_key(|&i| (!niche(i), Reverse(sizes[i].1), Reverse(sizes[i].0), i));
        if score(&headed) < score(&best) {
            best = headed;
        }
    }
    best
}

/// One unit and one non-empty payload whose word at offset zero cannot ordinarily be null.
/// Raw pointers, strings, empty containers and references to zero-sized values do not qualify.
pub fn leading_heap_niche(
    p: &Program,
    enum_id: usize,
    mut first: impl FnMut(usize) -> usize,
) -> Option<(usize, usize)> {
    let [a, b] = p.enums[enum_id].variants.as_slice() else { return None };
    let (unit, payload, mut ty) = match (&a.fields[..], &b.fields[..]) {
        ([], [f, ..]) => (0, 1, &f.ty),
        ([f, ..], []) => (1, 0, &f.ty),
        _ => return None,
    };
    loop {
        ty = match ty {
            Ty::Heap(_, alloc) if alloc.allocator_ty().is_none() => return Some((unit, payload)),
            Ty::Array(t, n) if *n > 0 => t,
            Ty::Tuple(ts) => ts.first()?,
            Ty::Struct(a) => {
                let s = &p.structs[a.id];
                if s.fields.is_empty() || s.repr_c || s.is_union || s.packed.is_some() || s.lang.is_some() {
                    return None;
                }
                &s.fields[first(a.id)].ty
            }
            _ => return None,
        };
    }
}
