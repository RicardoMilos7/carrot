//! Allocate flat Carrot names using public Rust paths, not rustdoc's unstable item IDs.
//! Reserve unique short names first, so adding a colliding type cannot steal an unrelated declaration's name.
use super::{Found, snake};
use crate::rustdoc::{Kind, Krate};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
    let mut taken = BTreeSet::new();
    for (stem, entries) in &groups {
        if let [entry] = entries.as_slice() {
            taken.insert(stem.clone());
            result.insert(entry.id, entry.name.clone());
        }
    }
    for entries in groups.values().filter(|entries| entries.len() > 1) {
        for entry in entries {
            // Use the nearest distinguishing suffix: `min2phase::search::Search` vs
            // `sq12phase::search::Search` needs the outer module, not just `SearchSearch`.
            let mut selected = None;
            for n in 1..=entry.path.len() {
                let name = qualified(entry, n);
                let key = snake(&name);
                if !taken.contains(&key)
                    && entries.iter().all(|other| other.id == entry.id || snake(&qualified(other, n)) != key)
                {
                    selected = Some(name);
                    break;
                }
            }
            let base = selected.unwrap_or_else(|| {
                if entry.path.is_empty() { format!("Root{}", entry.name) } else { qualified(entry, entry.path.len()) }
            });
            let mut name = base.clone();
            for suffix in 2u32.. {
                if taken.insert(snake(&name)) {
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
