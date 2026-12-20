//! Untagged Python unions projected as tagged Carrot values.
use std::fmt::Write as _;

use super::{BTreeMap, Ty, literal};

fn members(t: Ty, contains_none: &mut bool, out: &mut Vec<Ty>) {
    match t {
        Ty::None => *contains_none = true,
        Ty::Option(item) => {
            *contains_none = true;
            members(*item, contains_none, out);
        }
        Ty::Union(items) => {
            for item in items {
                members(item, contains_none, out);
            }
        }
        t => out.push(t),
    }
}

fn wire_domain(t: &Ty) -> &'static str {
    match t {
        Ty::Bool => "boolean",
        Ty::Int => "signed integer",
        Ty::Float => "float",
        Ty::Text => "string",
        Ty::Bytes => "bytes",
        Ty::List(_) | Ty::Tuple(_) | Ty::TupleOf(_) => "sequence",
        Ty::Set(_, false) => "set",
        Ty::Set(_, true) => "frozen set",
        // TypedDict and mappings both use exact dict objects at runtime. Reject rather
        // than guess a match, including empty containers and undeclared extra keys.
        Ty::Map(_) | Ty::Named(_) => "mapping or record",
        _ => unreachable!("nullable/union cases were flattened"),
    }
}

pub(super) fn joined(items: Vec<Ty>) -> Result<Ty, String> {
    let mut nullable = false;
    let mut flat = Vec::new();
    for item in items {
        members(item, &mut nullable, &mut flat);
    }
    flat.sort_by_cached_key(|t| (label(t), t.ct()));
    flat.dedup_by(|a, b| a.py() == b.py());
    if flat.len() > 6 {
        return Err("Python union exceeds six distinct non-null wire types".into());
    }
    let mut domains = super::BTreeSet::new();
    for t in &flat {
        if !domains.insert(wire_domain(t)) {
            return Err(format!("ambiguous Python union: two alternatives share the {} wire shape", wire_domain(t)));
        }
    }
    let t = match flat.len() {
        0 => return Ok(Ty::None),
        1 => flat.pop().unwrap(),
        _ => Ty::Union(flat),
    };
    Ok(if nullable { Ty::Option(Box::new(t)) } else { t })
}

fn label(t: &Ty) -> &'static str {
    match t {
        Ty::Bool => "Bool",
        Ty::Int => "Int",
        Ty::Float => "Float",
        Ty::Text => "String",
        Ty::Bytes => "Bytes",
        Ty::List(_) => "List",
        Ty::Tuple(_) | Ty::TupleOf(_) => "Tuple",
        Ty::Set(_, false) => "Set",
        Ty::Set(_, true) => "FrozenSet",
        Ty::Map(_) => "Map",
        Ty::Named(_) => "Record",
        _ => unreachable!("nullable/union cases were flattened"),
    }
}

pub(super) fn name(items: &[Ty]) -> String {
    let labels = items.iter().map(label).collect::<Vec<_>>().join("Or");
    if items
        .iter()
        .any(|t| matches!(t, Ty::List(_) | Ty::Map(_) | Ty::Named(_) | Ty::Tuple(_) | Ty::TupleOf(_) | Ty::Set(_, _)))
    {
        let detail = items.iter().map(Ty::py).collect::<Vec<_>>().join("|");
        return format!("PyUnion{labels}X{}", &carrot_sha256::hex(detail.as_bytes())[..12]);
    }
    format!("PyUnion{labels}")
}

pub(super) fn schema(items: &[Ty]) -> String {
    format!(
        "('union', ({}))",
        items.iter().map(|t| format!("({}, {})", literal(label(t)), t.py())).collect::<Vec<_>>().join(", ")
    )
}

pub(super) fn collect<'a>(t: &'a Ty, into: &mut BTreeMap<String, &'a [Ty]>) {
    match t {
        Ty::List(t) | Ty::Map(t) | Ty::Option(t) | Ty::TupleOf(t) | Ty::Set(t, _) => collect(t, into),
        Ty::Tuple(items) => {
            for item in items {
                collect(item, into);
            }
        }
        Ty::Union(items) => {
            into.insert(name(items), items);
            for item in items {
                collect(item, into);
            }
        }
        _ => {}
    }
}

pub(super) fn emit(ct: &mut String, types: BTreeMap<String, &[Ty]>) {
    for (name, items) in types {
        let _ = writeln!(
            ct,
            "\n/// A Python union with distinct wire alternatives. Use the variant corresponding to the Python type.\nenum {name}: Serialize, Deserialize {{"
        );
        for t in items {
            let _ = writeln!(ct, "    {}({}),", label(t), t.ct());
        }
        ct.push_str("}\n");
    }
}
