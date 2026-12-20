//! Accessors for explicitly typed module constants, without evaluating defaults.
use super::{
    BTreeMap, BTreeSet, Function, TokenKind, Ty, identifier, parse_type, separate, strip_comment, update_multiline,
};

pub(super) fn parse(text: &str, known: &BTreeSet<String>) -> Vec<Function> {
    let mut quotes = None;
    let mut constants = BTreeMap::<String, Function>::new();
    let mut ambiguous = BTreeSet::new();
    for (i, line) in text.lines().enumerate() {
        let began_in_literal = quotes.is_some();
        update_multiline(line, &mut quotes);
        if began_in_literal || quotes.is_some() || line.starts_with(char::is_whitespace) {
            continue;
        }
        let Some((name, annotation)) = strip_comment(line).split_once(':') else { continue };
        let name = name.trim_end();
        if !identifier(name) || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
            continue;
        }
        // Extract the type bracket but do not parse or evaluate any initializer,
        // which may be an arbitrary trusted expression in the runtime module.
        let Some(annotation) = annotation
            .trim_start()
            .strip_prefix("Final[")
            .or_else(|| annotation.trim_start().strip_prefix("typing.Final["))
            .or_else(|| annotation.trim_start().strip_prefix("typing_extensions.Final["))
        else {
            continue;
        };
        let found = annotation.match_indices(']').find_map(|(i, _)| {
            let (candidate, tail) = annotation.split_at(i);
            let tail = tail[1..].trim_start();
            if !tail.is_empty() && !tail.starts_with('=') {
                return None;
            }
            if separate(candidate, ',').is_err() {
                return None;
            }
            Some(candidate)
        });
        let Some(found) = found else { continue };
        let Ok(output) = parse_type(found, 0, known) else { continue };
        if matches!(output, Ty::None) {
            continue;
        }
        let operation = format!("get_{}", name.to_ascii_lowercase());
        if operation.len() > 128 || TokenKind::keyword(&operation).is_some() {
            continue;
        }
        if ambiguous.contains(&operation) || constants.remove(&operation).is_some() {
            ambiguous.insert(operation);
            continue;
        }
        if constants.len() >= 128 {
            break;
        }
        constants.insert(
            operation.clone(),
            Function {
                name: operation,
                python_name: name.to_owned(),
                constant: true,
                output,
                args: Vec::new(),
                docs: vec![format!("Read the verified Python module constant `{name}`.")],
                coroutine: false,
                line: (i + 1) as u32,
                column: 1,
            },
        );
    }
    constants.into_values().collect()
}
