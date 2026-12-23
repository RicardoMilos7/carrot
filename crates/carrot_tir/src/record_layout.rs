//! Storage order is not declaration order. The latter remains visible to evaluation, reflection,
//! comparisons, pattern matching and destruction. The backend supplies real target sizes and
//! alignments; the interpreter and the archive ABI predictor use the same ordering policy.
use crate::{LangItem, Program, StructDef, Ty};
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

/// A word inside a value with bit patterns no value of its type has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpareWord {
    /// A `bool` byte, 0 or 1.
    Bool,
    /// A `char`, at most 0x10FFFF.
    Char,
    /// The `i32` tag of an enum with this many variants.
    Tag(u64),
    /// A length, or the capacity word of a `String`: a value of the target's `usize` that no allocation reaches. The
    /// last byte of an inline `String` is its length, at most 23, with the high bit set, so it is never all ones.
    Size,
    /// A pointer that is never null.
    Pointer,
}

impl SpareWord {
    /// The word's spare pattern number `n`, or `None` when it has no more.
    fn pattern(self, n: u64) -> Option<i64> {
        let (first, count) = match self {
            SpareWord::Bool => (2, 254),
            SpareWord::Char => (0x11_0000, 1 << 16),
            SpareWord::Tag(variants) => (variants as i64, 1 << 16),
            SpareWord::Size => return (n < 1 << 16).then(|| -1 - n as i64),
            SpareWord::Pointer => (0, 1),
        };
        (n < count).then(|| first + n as i64)
    }
}

/// How an enum with one unit variant is stored without a tag: a pattern a word of its payload never has stands for
/// the unit variant, and any other says the payload is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Niche {
    /// The index of the variant without fields.
    pub unit: usize,
    /// The index of the variant with fields. The enum is laid out as they are.
    pub payload: usize,
    /// Where the word is, in bytes.
    pub offset: u64,
    pub word: SpareWord,
    /// Which of the word's spare patterns this enum uses: an enum around another one takes the next.
    taken: u64,
}

impl Niche {
    /// What the word holds in the unit variant, as a signed value of the word's width.
    pub fn pattern(&self) -> i64 {
        self.word.pattern(self.taken).expect("a niche takes a pattern the word has")
    }
}

/// The niche of an enum with exactly one unit variant and one variant with fields, when a word of the fields has a
/// pattern to spare. `size` gives the storage size and alignment of a type, and `pointer` is a pointer's size.
pub fn enum_niche(p: &Program, enum_id: usize, pointer: u64, size: &mut dyn FnMut(&Ty) -> (u64, u64)) -> Option<Niche> {
    let [a, b] = p.enums[enum_id].variants.as_slice() else { return None };
    let (unit, payload, fields) = match (&a.fields[..], &b.fields[..]) {
        ([], fields @ [_, ..]) => (0, 1, fields),
        (fields @ [_, ..], []) => (1, 0, fields),
        _ => return None,
    };
    // LLVM keeps only one bit of a `bool` inside a larger value, so its byte is free only when it is the whole
    // payload, which code generation then stores as a byte.
    if let [field] = fields
        && field.ty == Ty::Bool
    {
        return Some(Niche { unit, payload, offset: 0, word: SpareWord::Bool, taken: 0 });
    }
    let (offset, word, taken) = spare_field(p, fields.iter().map(|f| &f.ty), pointer, size)?;
    Some(Niche { unit, payload, offset, word, taken })
}

type Spare = (u64, SpareWord, u64);

/// The first spare word of fields stored in this order.
fn spare_field<'a>(
    p: &Program,
    fields: impl Iterator<Item = &'a Ty>,
    pointer: u64,
    size: &mut dyn FnMut(&Ty) -> (u64, u64),
) -> Option<Spare> {
    let mut end = 0u64;
    for ty in fields {
        let (bytes, align) = size(ty);
        let start = end.next_multiple_of(align.max(1));
        if let Some((offset, word, taken)) = spare(p, ty, pointer, size) {
            return Some((start + offset, word, taken));
        }
        end = start + bytes;
    }
    None
}

/// The offset of a spare word in a value of `ty`, and how many of its patterns are taken. Raw C pointers can be null
/// and C records can hold anything C wrote, so neither has one.
fn spare(p: &Program, ty: &Ty, pointer: u64, size: &mut dyn FnMut(&Ty) -> (u64, u64)) -> Option<Spare> {
    match ty {
        Ty::Char => Some((0, SpareWord::Char, 0)),
        Ty::Heap(_, alloc) if alloc.allocator_ty().is_none() => Some((0, SpareWord::Pointer, 0)),
        // A value without bytes can be at any address, null included.
        Ty::Ref { inner, .. } if size(inner).0 > 0 => Some((0, SpareWord::Pointer, 0)),
        // The code pointer of a closure, and the vtable of an `any`.
        Ty::Fn { .. } => Some((0, SpareWord::Pointer, 0)),
        Ty::Any(_) => Some((pointer, SpareWord::Pointer, 0)),
        // The pointer of an empty view, string, or container may be null, but no length is `usize.MAX`.
        Ty::Str | Ty::Slice(_) => Some((pointer, SpareWord::Size, 0)),
        Ty::String => Some((2 * pointer, SpareWord::Size, 0)),
        Ty::Array(elem, n) if *n > 0 => spare(p, elem, pointer, size),
        Ty::Tuple(fields) => spare_field(p, fields.iter(), pointer, size),
        Ty::Struct(a) => {
            let s = &p.structs[a.id];
            if matches!(s.lang, Some(LangItem::List | LangItem::Map)) {
                return Some((pointer, SpareWord::Size, 0));
            }
            if s.repr_c || s.is_union || s.packed.is_some() || s.lang.is_some() {
                return None;
            }
            let sizes: Vec<_> = s.fields.iter().map(|f| size(&f.ty)).collect();
            let order = field_order(s, &sizes);
            spare_field(p, order.iter().map(|&i| &s.fields[i].ty), pointer, size)
        }
        Ty::Enum(a) => match enum_niche(p, a.id, pointer, size) {
            Some(n) => n.word.pattern(n.taken + 1).map(|_| (n.offset, n.word, n.taken + 1)),
            None => Some((0, SpareWord::Tag(p.enums[a.id].variants.len() as u64), 0)),
        },
        _ => None,
    }
}
