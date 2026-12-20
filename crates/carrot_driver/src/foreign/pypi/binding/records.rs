//! Static projections of simple dataclass, TypedDict and NamedTuple values.
use super::{BTreeMap, BTreeSet, TokenKind, Ty, identifier, parse_type, separate, strip_comment};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Dataclass,
    TypedDict,
    NamedTuple,
}

impl Kind {
    pub(super) fn wire(self) -> &'static str {
        match self {
            Self::Dataclass => "dataclass",
            Self::TypedDict => "dict",
            Self::NamedTuple => "namedtuple",
        }
    }
}

pub(super) struct Record {
    pub(super) name: String,
    pub(super) kind: Kind,
    pub(super) fields: Vec<(String, Ty)>,
    pub(super) line: u32,
}

fn class_head(line: &str, dataclass: bool) -> Option<(&str, Kind)> {
    let line = strip_comment(line.trim_end()).trim_end().strip_suffix(':')?.strip_prefix("class ")?;
    let (name, rest) = line.split_once('(').unwrap_or((line, ""));
    let name = name.trim();
    if !identifier(name)
        || !name.starts_with(|c: char| c.is_ascii_uppercase())
        || TokenKind::keyword(name).is_some()
        || matches!(name, "String" | "List" | "Map" | "Option" | "Module" | "Duration" | "Result" | "Self")
        || name.starts_with("Carrot")
        || name.starts_with("PyUnion")
    {
        return None;
    }
    let kind = match rest.trim() {
        "" if dataclass => Kind::Dataclass,
        "TypedDict)" | "typing.TypedDict)" if !dataclass => Kind::TypedDict,
        "NamedTuple)" | "typing.NamedTuple)" if !dataclass => Kind::NamedTuple,
        _ => return None,
    };
    Some((name, kind))
}

pub(super) fn parse(text: &str) -> (BTreeMap<String, Record>, Vec<String>) {
    let lines = text.lines().collect::<Vec<_>>();
    let mut candidates = BTreeMap::new();
    let mut dataclass = false;
    let mut quotes = None;
    for (i, line) in lines.iter().enumerate() {
        let began_in_literal = quotes.is_some();
        super::update_multiline(line, &mut quotes);
        if began_in_literal || quotes.is_some() {
            dataclass = false;
            continue;
        }
        let line = strip_comment(line).trim_end();
        if line.starts_with('@') {
            dataclass = matches!(
                line,
                "@dataclass"
                    | "@dataclasses.dataclass"
                    | "@dataclass(frozen=True)"
                    | "@dataclasses.dataclass(frozen=True)"
            );
            continue;
        }
        let annotated = std::mem::take(&mut dataclass);
        if let Some((name, kind)) = class_head(line, annotated) {
            candidates.insert(name.to_owned(), (kind, i));
            if candidates.len() >= 128 {
                break;
            }
        }
    }
    let names = candidates.keys().cloned().collect::<BTreeSet<_>>();
    let mut unresolved = BTreeMap::new();
    let mut notes = Vec::new();
    for (name, (kind, i)) in candidates {
        let result = fields(&lines[i + 1..], &names);
        match result {
            Ok(fields) => {
                let record = Record { name: name.clone(), kind, fields, line: (i + 1) as u32 };
                unresolved.insert(name, record);
            }
            Err(e) => notes.push(format!("{name}: {e}")),
        }
    }

    let mut ready = BTreeMap::new();
    loop {
        let mut safe = Vec::new();
        for (name, record) in &unresolved {
            if record.fields.iter().all(|(_, v)| v.has_only_known_records(&ready)) {
                safe.push(name.clone());
            }
        }
        if safe.is_empty() {
            break;
        }
        for name in safe {
            let item = unresolved.remove(&name).unwrap();
            ready.insert(name, item);
        }
    }
    notes.extend(
        unresolved
            .keys()
            .map(|name| format!("{name}: cyclic or unsupported record fields require an explicit adapter")),
    );
    (ready, notes)
}

fn fields(lines: &[&str], known: &BTreeSet<String>) -> Result<Vec<(String, Ty)>, String> {
    let mut fields = Vec::new();
    let mut names = BTreeSet::new();
    let mut indent = None;
    let mut quotes = None;
    for line in lines {
        let began_in_literal = quotes.is_some();
        super::update_multiline(line, &mut quotes);
        if began_in_literal || quotes.is_some() || ["\"\"\"", "'''"].iter().any(|q| line.trim_start().starts_with(q)) {
            continue;
        }
        let line = strip_comment(line).trim_end();
        if line.is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            if line.starts_with('\t') {
                return Err("tab-indented record fields are not supported".into());
            }
            break;
        }
        let content = line.trim_start();
        let width = line.len() - content.len();
        match indent {
            None => indent = Some(width),
            Some(previous) if previous != width => {
                return Err("record requires simple singly annotated value fields".into());
            }
            _ => {}
        }
        let (key, value) =
            content.split_once(':').ok_or("record contains a method, property or unsupported declaration")?;
        let key = key.trim();
        if !identifier(key) || TokenKind::keyword(key).is_some() || !names.insert(key) || fields.len() >= 64 {
            return Err(format!("invalid, duplicate or excessive record field {key:?}"));
        }
        let parts = separate(value, '=')?;
        if parts.get(1).is_some_and(|rhs| rhs.contains('(')) {
            return Err("record field constructors or factories require an explicit adapter".into());
        }
        let ty = parse_type(parts[0], 0, known)?;
        if matches!(ty, Ty::None) {
            return Err("None-only record fields require an explicit adapter".into());
        }
        fields.push((key.to_owned(), ty));
    }
    if fields.is_empty() {
        return Err("record is missing annotated fields".into());
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_acyclic_fully_typed_record_shapes_are_accepted() {
        let src = "@dataclass\nclass Point:\n    x: int\n    y: int\n\nclass Label(TypedDict):\n    points: list[Point]\nclass Cycle(TypedDict):\n    c: Cycle\nclass Untyped(TypedDict, total=False):\n    x: int\n";
        let (valid, notes) = parse(src);
        assert!(valid.contains_key("Point"));
        assert!(valid.contains_key("Label"));
        assert!(!valid.contains_key("Cycle"));
        assert!(!valid.contains_key("Untyped"));
        assert_eq!(notes.len(), 1);
    }
}
