//! Allocate flat Carrot names using public Rust paths, not rustdoc's unstable item IDs.
//! Reserve unique short names first, so adding a colliding type cannot steal an unrelated declaration's name.
use super::{Found, is_carrot_ident, snake};
use crate::rustdoc::{Kind, Krate};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// These are referenced by the generated module itself. Letting a Rust crate shadow them can change the
// meaning of unrelated wrappers (e.g. Option/Result, or a shadow CPtr in an unsafe declaration).
const SUPPORT: &[&str] = &[
    "String",
    "List",
    "Option",
    "Result",
    "CPtr",
    "CVoid",
    "CChar",
    "Copy",
    "Clone",
    "Eq",
    "Drop",
    "Self",
    "CarrotRustValue",
    "CarrotRustReturn",
    "bool",
    "str",
    "usize",
    "isize",
    "u8",
    "u16",
    "u32",
    "u64",
    "i8",
    "i16",
    "i32",
    "i64",
    "f32",
    "f64",
];
const SUFFIXES: &[&str] = &["", "Owned", "Ref", "StaticRef", "Value"];

/// Reserve both the nominal type and every possible checked/raw companion before classifying it: none of
/// those declarations may silently shadow another Rust type or its ABI function-name stem.
pub(super) fn family(n: &str) -> impl Iterator<Item = String> + '_ {
    SUFFIXES.iter().map(move |s| snake(&format!("{n}{s}")))
}
pub(super) fn available(taken: &BTreeSet<String>, n: &str) -> bool {
    is_carrot_ident(n) && family(n).all(|k| !taken.contains(&k))
}
pub(super) fn support_names() -> BTreeSet<String> {
    SUPPORT.iter().map(|n| snake(n)).collect()
}
pub(super) fn type_names(found: &[Found], krate: &Krate) -> HashMap<u32, String> {
    let mut groups = BTreeMap::<String, Vec<&Found>>::new();
    for entry in found {
        if krate
            .item(entry.id)
            .is_some_and(|it| matches!(it.kind, Kind::Struct { .. } | Kind::Enum { .. } | Kind::OwnedCollectionAlias))
        {
            groups.entry(snake(&entry.name)).or_default().push(entry);
        }
    }
    let mut result = HashMap::new();
    let mut taken = support_names();
    for entries in groups.values() {
        if let [entry] = entries.as_slice()
            && available(&taken, &entry.name)
        {
            taken.extend(family(&entry.name));
            result.insert(entry.id, entry.name.clone());
        }
    }
    for entries in groups.values() {
        for entry in entries {
            if result.contains_key(&entry.id) {
                continue;
            }
            // Use the nearest distinguishing suffix: `min2phase::search::Search` vs
            // `sq12phase::search::Search` needs the outer module, not just `SearchSearch`.
            let mut selected = None;
            for n in 1..=entry.path.len() {
                let name = qualified(entry, n);
                let key = snake(&name);
                if available(&taken, &name)
                    && entries.iter().all(|other| other.id == entry.id || snake(&qualified(other, n)) != key)
                {
                    selected = Some(name);
                    break;
                }
            }
            let base = selected.unwrap_or_else(|| {
                if entry.path.is_empty() { format!("Root{}", entry.name) } else { qualified(entry, entry.path.len()) }
            });
            if !is_carrot_ident(&base) {
                result.insert(entry.id, base);
                continue;
            }
            let mut name = base.clone();
            for suffix in 2u32.. {
                if available(&taken, &name) {
                    taken.extend(family(&name));
                    break;
                }
                name = format!("{base}{suffix}");
            }
            result.insert(entry.id, name);
        }
    }
    result
}

fn qualified(entry: &Found, n: usize) -> String {
    let mut name = String::new();
    for segment in entry.path.iter().skip(entry.path.len().saturating_sub(n)) {
        for word in segment.split('_').filter(|w| !w.is_empty()) {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                name.extend(first.to_uppercase());
            }
            name.extend(chars);
        }
    }
    name.push_str(&entry.name);
    name
}
