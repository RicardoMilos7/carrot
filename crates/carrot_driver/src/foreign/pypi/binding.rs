//! Deliberately static PEP 561 projections for JSON-safe Python functions.
mod constants;
mod handles;
mod records;
mod unions;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use carrot_lsp::json::Json;
use carrot_syntax::token::TokenKind;

use super::super::Origin;

const MAX_SIGNATURE: usize = 8192;
const MAX_CALLABLES: usize = 512;

#[derive(Clone, Debug)]
enum Ty {
    Bool,
    Int,
    Float,
    Text,
    Bytes,
    None,
    List(Box<Ty>),
    Map(Box<Ty>),
    Option(Box<Ty>),
    Named(String),
    Union(Vec<Ty>),
    Tuple(Vec<Ty>),
    TupleOf(Box<Ty>),
    Set(Box<Ty>, bool),
}

impl Ty {
    fn has_only_known_records(&self, known: &BTreeMap<String, records::Record>) -> bool {
        match self {
            Self::Named(name) => known.contains_key(name),
            Self::Union(items) | Self::Tuple(items) => items.iter().all(|t| t.has_only_known_records(known)),
            Self::Option(v) | Self::List(v) | Self::Map(v) | Self::TupleOf(v) | Self::Set(v, _) => {
                v.has_only_known_records(known)
            }
            _ => true,
        }
    }

    fn ct(&self) -> String {
        match self {
            Self::Bool => "bool".into(),
            Self::Int => "i64".into(),
            Self::Float => "f64".into(),
            Self::Text => "String".into(),
            Self::Bytes => "List<u8>".into(),
            Self::None => "()".into(),
            Self::List(t) | Self::TupleOf(t) | Self::Set(t, _) => format!("List<{}>", t.ct()),
            Self::Tuple(items) => format!("({})", items.iter().map(Self::ct).collect::<Vec<_>>().join(", ")),
            Self::Map(t) => format!("Map<String, {}>", t.ct()),
            Self::Option(t) => format!("Option<{}>", t.ct()),
            Self::Named(name) => name.clone(),
            Self::Union(items) => unions::name(items),
        }
    }

    fn py(&self) -> String {
        match self {
            Self::Bool => "('bool',)".into(),
            Self::Int => "('int',)".into(),
            Self::Float => "('float',)".into(),
            Self::Text => "('str',)".into(),
            Self::Bytes => "('bytes',)".into(),
            Self::None => "('none',)".into(),
            Self::List(t) => format!("('list', {})", t.py()),
            Self::TupleOf(t) => format!("('tuple_of', {})", t.py()),
            Self::Tuple(items) => format!("('tuple', ({}))", items.iter().map(Self::py).collect::<Vec<_>>().join(", ")),
            Self::Set(t, frozen) => format!("('{}', {})", if *frozen { "frozenset" } else { "set" }, t.py()),
            Self::Map(t) => format!("('map', {})", t.py()),
            Self::Option(t) => format!("('optional', {})", t.py()),
            Self::Named(name) => format!("('record', {})", literal(name)),
            Self::Union(items) => unions::schema(items),
        }
    }
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(super) fn check_module(module: &str) -> Result<(), String> {
    if module.len() > 256 || !module.split('.').all(identifier) {
        return Err("Python module must be a dotted public import name".into());
    }
    Ok(())
}

pub(super) fn sample_path(module: &str, path: &str) -> bool {
    let root = module.split('.').next().unwrap();
    let stub_root = format!("{root}-stubs/");
    path == format!("{root}.pyi")
        || path == format!("{root}.py")
        || (path.starts_with(&format!("{root}/")) || path.starts_with(&stub_root))
            && (path.ends_with(".pyi") || path.ends_with(".py") || path.ends_with("/py.typed"))
}

#[derive(Clone, Debug)]
struct Parameter {
    name: String,
    t: Ty,
    positional: bool,
    default: Option<String>,
}

#[derive(Clone, Debug)]
struct Function {
    name: String,
    python_name: String,
    constant: bool,
    output: Ty,
    args: Vec<Parameter>,
    docs: Vec<String>,
    coroutine: bool,
    line: u32,
    column: u32,
}

fn literal(s: &str) -> String {
    Json::from(s).to_text()
}

/// Unlike the adapter's Python string literal, a Carrot literal treats braces
/// as interpolation, including when a workspace directory contains them.
fn carrot_literal(s: &str) -> String {
    literal(s).replace('{', "{{").replace('}', "}}")
}

fn parse_type(mut src: &str, depth: u8, known: &BTreeSet<String>) -> Result<Ty, String> {
    if depth > 12 {
        return Err("type nesting exceeds 12".into());
    }
    src = src.trim().trim_matches(['\'', '"']).trim();
    let union = separate(src, '|')?;
    if union.len() > 1 {
        return unions::joined(union.iter().map(|item| parse_type(item, depth + 1, known)).collect::<Result<_, _>>()?);
    }
    let short = |name| match name {
        "bool" | "builtins.bool" => Ok(Ty::Bool),
        "int" | "builtins.int" => Ok(Ty::Int),
        "float" | "builtins.float" => Ok(Ty::Float),
        "str" | "builtins.str" => Ok(Ty::Text),
        "bytes" | "builtins.bytes" => Ok(Ty::Bytes),
        "None" => Ok(Ty::None),
        name if known.contains(name) => Ok(Ty::Named(name.to_owned())),
        _ => Err(format!("unsupported Python annotation {name:?}")),
    };
    let Some((head, args)) = src.split_once('[') else { return short(src) };
    let args = separate(args.strip_suffix(']').ok_or("unfinished generic type")?, ',')?;
    let name = head
        .trim()
        .strip_prefix("typing.")
        .or_else(|| head.trim().strip_prefix("collections.abc."))
        .unwrap_or(head.trim());
    match (name, args.as_slice()) {
        ("list" | "List" | "Sequence", [arg]) => {
            let item = parse_type(arg, depth + 1, known)?;
            if matches!(item, Ty::None) {
                return Err("list of None values needs an explicit adapter".into());
            }
            Ok(Ty::List(Box::new(item)))
        }
        ("dict" | "Dict" | "Mapping", [key, arg]) if key.trim() == "str" => {
            let item = parse_type(arg, depth + 1, known)?;
            if matches!(item, Ty::None) {
                return Err("map of None values needs an explicit adapter".into());
            }
            Ok(Ty::Map(Box::new(item)))
        }
        ("Union", args) if !args.is_empty() => {
            unions::joined(args.iter().map(|item| parse_type(item, depth + 1, known)).collect::<Result<_, _>>()?)
        }
        ("tuple" | "Tuple", [arg, "..."]) => {
            let item = parse_type(arg, depth + 1, known)?;
            if matches!(item, Ty::None) {
                return Err("tuple of None values requires an explicit adapter".into());
            }
            Ok(Ty::TupleOf(Box::new(item)))
        }
        ("tuple" | "Tuple", items) if (2..=4).contains(&items.len()) => {
            let items = items.iter().map(|arg| parse_type(arg, depth + 1, known)).collect::<Result<Vec<_>, _>>()?;
            if items.iter().any(|t| matches!(t, Ty::None)) {
                return Err("None-only tuple elements require an explicit adapter".into());
            }
            Ok(Ty::Tuple(items))
        }
        ("set" | "Set" | "frozenset" | "FrozenSet", [arg]) => {
            let item = parse_type(arg, depth + 1, known)?;
            if !matches!(item, Ty::Bool | Ty::Int | Ty::Float | Ty::Text | Ty::Bytes) {
                return Err("only scalar homogeneous Python sets have a deterministic wire order".into());
            }
            Ok(Ty::Set(Box::new(item), matches!(name, "frozenset" | "FrozenSet")))
        }
        ("Optional", [arg]) => {
            let item = parse_type(arg, depth + 1, known)?;
            if matches!(item, Ty::None | Ty::Option(_)) {
                return Err("ambiguous nested nullable annotation".into());
            }
            Ok(Ty::Option(Box::new(item)))
        }
        ("Annotated", [arg, ..]) => parse_type(arg, depth + 1, known),
        _ => Err(format!("unsupported Python generic annotation {src:?}")),
    }
}

fn separate(text: &str, delimiter: char) -> Result<Vec<&str>, String> {
    let mut result = Vec::new();
    let mut begin = 0;
    let mut quote = None;
    let mut escape = false;
    let mut depth = Vec::new();
    for (i, c) in text.char_indices() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                '"' | '\'' => quote = Some(c),
                '(' | '[' | '{' => depth.push(c),
                ')' | ']' | '}' => {
                    let expected = match c {
                        ')' => '(',
                        ']' => '[',
                        _ => '{',
                    };
                    if depth.pop() != Some(expected) {
                        return Err("unbalanced Python annotation".into());
                    }
                }
                c if c == delimiter && depth.is_empty() => {
                    result.push(text[begin..i].trim());
                    begin = i + c.len_utf8();
                }
                _ => {}
            }
        }
        if depth.len() > 32 {
            return Err("Python declaration exceeds nesting limit".into());
        }
    }
    if quote.is_some() || !depth.is_empty() {
        return Err("unbalanced Python signature".into());
    }
    result.push(text[begin..].trim());
    Ok(result)
}

fn carrot_default(t: &Ty, value: &str) -> Option<String> {
    let value = value.trim();
    match (t, value) {
        (Ty::Bool, "True") => Some("true".into()),
        (Ty::Bool, "False") => Some("false".into()),
        (Ty::Option(t), "None") if matches!(**t, Ty::Bool | Ty::Int | Ty::Float) => Some("Option.None".into()),
        (Ty::Int, s) => s.parse::<i64>().ok().filter(|n| *n != i64::MIN).map(|n| n.to_string()),
        (Ty::Float, s) => {
            let n = s.parse::<f64>().ok()?;
            // Keep a finite, plain ASCII literal; never splice Python expressions into Carrot.
            if !n.is_finite() || !s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'))
            {
                return None;
            }
            Some(format!("{n:e}"))
        }
        _ => None,
    }
}

fn signature(text: &str, known: &BTreeSet<String>) -> Result<Function, String> {
    let (text, coroutine) = text
        .strip_prefix("async def ")
        .map_or_else(|| (text.strip_prefix("def ").unwrap_or(text), false), |t| (t, true));
    let (name, body) = text.split_once('(').ok_or("missing parameter list")?;
    let name = name.trim();
    if !identifier(name)
        || TokenKind::keyword(name).is_some()
        || matches!(name, "call" | "distribution" | "python_import_path" | "python_runtime_import_path")
    {
        return Err("private, reserved or nonportable function name".into());
    }
    let remaining = body_without_colon(body)?.trim();
    // Strip the closing parameter parenthesis by locating the top-level result arrow.
    let mut end = None;
    for (i, _) in remaining.match_indices("->") {
        let prefix = remaining[..i].trim_end();
        if let Some(prefix) = prefix.strip_suffix(')')
            && separate(prefix, ',').is_ok()
        {
            end = Some((prefix, remaining[i + 2..].trim()));
            break;
        }
    }
    let (parameters, output) = end.ok_or("every generated function must declare its return type")?;
    let output = parse_type(output, 0, known)?;
    let mut args = Vec::<Parameter>::new();
    let mut names = BTreeSet::new();
    for param in separate(parameters, ',')? {
        if matches!(param, "" | "*") {
            continue;
        }
        if param == "/" {
            for p in &mut args {
                p.positional = true;
            }
            continue;
        }
        let (p, annotated) = param.split_once(':').ok_or("all generated parameters must be annotated")?;
        let p = p.trim();
        if !identifier(p)
            || p.starts_with('*')
            || TokenKind::keyword(p).is_some()
            || matches!(p, "carrot_input" | "carrot_module")
            || !names.insert(p)
        {
            return Err(format!("unsupported Python parameter {p:?}"));
        }
        let annotation = separate(annotated, '=')?;
        let t = parse_type(annotation.first().copied().unwrap_or(""), 0, known)?;
        let default = annotation.get(1).and_then(|v| carrot_default(&t, v));
        if matches!(t, Ty::None) || args.len() >= 32 {
            return Err("unsupported None parameter or more than 32 parameters".into());
        }
        args.push(Parameter { name: p.to_owned(), t, positional: false, default });
    }
    Ok(Function {
        name: name.to_owned(),
        python_name: name.to_owned(),
        constant: false,
        output,
        args,
        docs: Vec::new(),
        coroutine,
        line: 0,
        column: 0,
    })
}

// The unpaired ')' closing this declaration is not ledgered as an inner annotation.
// Prefix '(' for the top-level colon scan and discard it after finding the body boundary.
fn body_without_colon(src: &str) -> Result<&str, String> {
    let at = src.rfind(':').ok_or("missing Python declaration colon")?;
    let mut at = at;
    // A one-line stub or definition has a body after its signature. Scan past return annotation
    // colons (e.g. Annotated metadata) by ensuring the left hand side has balanced brackets.
    while let Some(left) = src.get(..at) {
        if separate(&format!("({left}"), ':').is_ok() {
            return Ok(left);
        }
        at = left.rfind(':').ok_or("unbalanced Python signature")?;
    }
    Err("invalid Python declaration".into())
}

fn docs(lines: &[&str]) -> Vec<String> {
    let mut it = lines.iter().copied().skip_while(|line| line.trim().is_empty());
    let Some(first) = it.next() else { return Vec::new() };
    if !first.starts_with([' ', '\t']) {
        return Vec::new();
    }
    let head = first.trim_start();
    let Some(quote) = ["\"\"\"", "'''"].into_iter().find(|q| head.starts_with(q)) else { return Vec::new() };
    let mut docs = Vec::new();
    for line in std::iter::once(&head[3..]).chain(it).take(16) {
        let (body, end) = line.split_once(quote).map_or((line, false), |(s, _)| (s, true));
        let body = body.trim();
        if !body.is_empty() {
            docs.push(body.chars().filter(|ch| !ch.is_control()).take(200).collect());
        }
        if end {
            break;
        }
    }
    docs
}

fn read_signature(
    lines: &[&str],
    first: usize,
    signature: impl Fn(&str) -> Result<Function, String>,
) -> Result<Function, String> {
    let mut sig = String::new();
    let mut result = Err("could not statically read signature".into());
    let mut end = first;
    for (j, piece) in lines.iter().enumerate().skip(first).take(96) {
        if j != first && !piece.starts_with([' ', '\t', '#', ')']) && !piece.trim().is_empty() {
            break;
        }
        let piece = strip_comment(piece);
        if sig.len() + piece.len() > MAX_SIGNATURE {
            break;
        }
        sig.push_str(piece);
        sig.push(' ');
        result = signature(sig.trim_end());
        end = j;
        if body_without_colon(sig.split_once('(').map_or("", |(_, p)| p)).is_ok() {
            break;
        }
    }
    let mut f = result?;
    f.docs = docs(&lines[end + 1..]);
    f.line = (first + 1) as u32;
    f.column = if f.coroutine { 11 } else { 5 };
    Ok(f)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Decorator {
    None,
    Overload,
    Unsupported,
}

fn overload_suffix(t: &Ty) -> String {
    match t {
        Ty::Bool => "bool".into(),
        Ty::Int => "int".into(),
        Ty::Float => "float".into(),
        Ty::Text => "string".into(),
        Ty::Bytes => "bytes".into(),
        Ty::List(t) => format!("list_{}", overload_suffix(t)),
        Ty::TupleOf(t) => format!("tuple_of_{}", overload_suffix(t)),
        Ty::Tuple(items) => format!("tuple_{}", items.iter().map(overload_suffix).collect::<Vec<_>>().join("_")),
        Ty::Set(t, frozen) => format!("{}_{}", if *frozen { "frozenset" } else { "set" }, overload_suffix(t)),
        Ty::Map(t) => format!("map_{}", overload_suffix(t)),
        Ty::Option(t) => format!("optional_{}", overload_suffix(t)),
        Ty::Named(name) => name.to_ascii_lowercase(),
        Ty::Union(items) => items.iter().map(overload_suffix).collect::<Vec<_>>().join("_or_"),
        Ty::None => "none".into(),
    }
}

fn definitions(text: &str, known: &BTreeSet<String>) -> (BTreeMap<String, Option<Function>>, Vec<String>) {
    let lines = text.lines().collect::<Vec<_>>();
    let mut found = BTreeMap::new();
    let mut overloads = BTreeMap::<String, Vec<Function>>::new();
    let mut reserved = BTreeSet::new();
    let mut skipped = Vec::new();
    let mut multiline = None;
    let mut declaration = Decorator::None;
    for (i, line) in lines.iter().enumerate() {
        let began_in_literal = multiline.is_some();
        update_multiline(line, &mut multiline);
        if began_in_literal || multiline.is_some() {
            declaration = Decorator::None;
            continue;
        }
        if line.starts_with('@') {
            declaration = match (declaration, strip_comment(line).trim_end()) {
                (Decorator::None, "@overload" | "@typing.overload" | "@typing_extensions.overload") => {
                    Decorator::Overload
                }
                _ => Decorator::Unsupported,
            };
            continue;
        }
        let Some(head) = line.strip_prefix("def ").or_else(|| line.strip_prefix("async def ")) else {
            if !line.starts_with([' ', '\t', '#']) && !line.trim().is_empty() {
                declaration = Decorator::None;
            }
            continue;
        };
        let decorated = std::mem::replace(&mut declaration, Decorator::None);
        let raw_name = head.split_once('(').map(|p| p.0.trim()).unwrap_or("");
        if !identifier(raw_name) || (!reserved.contains(raw_name) && reserved.len() >= MAX_CALLABLES) {
            continue;
        }
        reserved.insert(raw_name.to_owned());
        if decorated == Decorator::Overload {
            let group = overloads.entry(raw_name.to_owned()).or_default();
            if group.len() >= 32 {
                continue;
            }
            match read_signature(&lines, i, |s| signature(s, known)) {
                Ok(f) => group.push(f),
                Err(e) => skipped.push(format!("{raw_name} overload on line {}: {e}", i + 1)),
            }
            continue;
        }
        // Inline PEP 561 modules pair overload declarations with one real Python implementation.
        // Its broad annotation does not take precedence over the checked variants.
        if overloads.contains_key(raw_name) {
            continue;
        }
        if decorated == Decorator::Unsupported || found.contains_key(raw_name) {
            found.insert(raw_name.to_owned(), None);
            skipped.push(format!("{raw_name}: decorated or redefined declaration; use call with an explicit schema"));
            continue;
        }
        match read_signature(&lines, i, |s| signature(s, known)) {
            Ok(f) => {
                found.insert(f.name.clone(), Some(f));
            }
            Err(e) => {
                found.insert(raw_name.to_owned(), None);
                skipped.push(format!("{raw_name}: {e}"));
            }
        }
    }

    for (name, variants) in overloads {
        found.remove(&name);
        let mut by_args = BTreeMap::<String, Vec<Function>>::new();
        for f in variants {
            // Fixed shapes get named entry points, not compile-time or dynamic overload guessing.
            let key = f
                .args
                .iter()
                .map(|p| format!("{}:{}:{}", p.name, p.t.ct(), p.positional))
                .collect::<Vec<_>>()
                .join(",");
            by_args.entry(key).or_default().push(f);
        }
        for (key, mut group) in by_args {
            let mut first = group.remove(0);
            if group.iter().any(|f| {
                f.output.ct() != first.output.ct()
                    || f.coroutine != first.coroutine
                    || f.args.iter().zip(&first.args).any(|(a, b)| a.default != b.default)
            }) {
                skipped.push(format!(
                    "{name}: declarations with the same argument types disagree on return, defaults or async behavior"
                ));
                continue;
            }
            let suffix = if first.args.is_empty() {
                "empty".to_owned()
            } else {
                first.args.iter().map(|p| overload_suffix(&p.t)).collect::<Vec<_>>().join("_")
            };
            let mut alias = format!("{name}_by_{suffix}");
            if alias.len() > 96 || reserved.contains(&alias) {
                alias = format!("{}_by_x{}", &name[..name.len().min(64)], &carrot_sha256::hex(key.as_bytes())[..14]);
            }
            if !reserved.insert(alias.clone()) || found.len() >= MAX_CALLABLES {
                skipped.push(format!("{name}: overload alias collides or exceeds the binding limit"));
                continue;
            }
            first.name = alias.clone();
            first.docs.push(format!("Typed overload of Python `{name}`."));
            found.insert(alias, Some(first));
        }
    }
    for f in constants::parse(text, known) {
        if found.len() >= MAX_CALLABLES {
            break;
        }
        if reserved.contains(&f.name) {
            skipped.push(format!("{}: generated getter conflicts with an existing callable", f.python_name));
        } else {
            found.insert(f.name.clone(), Some(f));
        }
    }
    (found, skipped)
}

/// Track Python triple-quoted strings anywhere in a file, without evaluating them.
fn update_multiline(line: &str, active: &mut Option<u8>) {
    let line = line.as_bytes();
    let mut i = 0;
    let mut quote = None;
    while i < line.len() {
        let c = line[i];
        if let Some(q) = *active {
            if c == b'\\' {
                i = i.saturating_add(2);
            } else if line.get(i..i + 3) == Some(&[q, q, q]) {
                *active = None;
                i += 3;
            } else {
                i += 1;
            }
        } else if let Some(q) = quote {
            if c == b'\\' {
                i = i.saturating_add(2);
            } else {
                if c == q {
                    quote = None;
                }
                i += 1;
            }
        } else if c == b'#' {
            break;
        } else if matches!(c, b'\'' | b'"') {
            if line.get(i..i + 3) == Some(&[c, c, c]) {
                *active = Some(c);
                i += 3;
            } else {
                quote = Some(c);
                i += 1;
            }
        } else {
            i += 1;
        }
    }
}

fn strip_comment(s: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
        } else if matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if c == '#' {
            return &s[..i];
        }
    }
    s
}

fn source_candidates(module: &str) -> Vec<String> {
    let path = module.replace('.', "/");
    let (head, rest) = path.split_once('/').unwrap_or((&path, ""));
    let stub_path = if rest.is_empty() { format!("{head}-stubs") } else { format!("{head}-stubs/{rest}") };
    vec![
        format!("{stub_path}.pyi"),
        format!("{stub_path}/__init__.pyi"),
        format!("{path}.pyi"),
        format!("{path}/__init__.pyi"),
        format!("{path}.py"),
        format!("{path}/__init__.py"),
    ]
}

fn select<'a>(module: &str, sampled: &'a BTreeMap<String, Vec<u8>>) -> Result<Option<(&'a str, &'a str)>, String> {
    let path = module.replace('.', "/");
    let root = path.split('/').next().unwrap();
    let typed = sampled.contains_key(&format!("{root}/py.typed"));
    for file in source_candidates(module) {
        if file.ends_with(".py") && !typed {
            continue;
        }
        if let Some((file, content)) = sampled.get_key_value(&file) {
            let text =
                std::str::from_utf8(content).map_err(|_| format!("binding declarations are not UTF-8: {file}"))?;
            return Ok(Some((file, text)));
        }
    }
    Ok(None)
}

pub(super) struct Generated {
    pub bundle: Option<String>,
    pub source: String,
    pub adapter: String,
    pub origin: Option<String>,
    pub origins: Vec<Origin>,
}

pub(super) fn generate(
    module: &str,
    sampled: &BTreeMap<String, Vec<u8>>,
    site: &Path,
    adapter: &Path,
    interpreter: &str,
    python: &str,
    bundle: Option<(&str, &str)>,
) -> Result<Generated, String> {
    let chosen = select(module, sampled)?;
    let (records, mut skipped) =
        chosen.map_or_else(|| (BTreeMap::new(), Vec::new()), |(_, source)| records::parse(source));
    let known = records.keys().cloned().collect::<BTreeSet<_>>();
    let (classes, class_notes) =
        chosen.map_or_else(|| (BTreeMap::new(), Vec::new()), |(_, source)| handles::parse(source, &known));
    skipped.extend(class_notes);
    let (defs, function_notes) =
        chosen.map_or_else(|| (BTreeMap::new(), Vec::new()), |(_, source)| definitions(source, &known));
    skipped.extend(function_notes);
    if chosen.is_none() {
        skipped.push(
            "no statically usable PEP 561 declarations for this Python module; use call with an explicit schema".into(),
        );
    }
    let origin = chosen.map(|(file, _)| file.to_owned());
    let mut origins = origin.as_ref().map_or_else(Vec::new, |file| {
        defs.values()
            .filter_map(Option::as_ref)
            .map(|f| Origin { item: f.name.clone(), path: site.join(file), line: f.line, column: f.column })
            .collect()
    });
    if let Some(file) = &origin {
        for class in classes.values() {
            origins.extend(handles::origins(class, &site.join(file)));
        }
        origins.extend(records.values().map(|record| Origin {
            item: record.name.clone(),
            path: site.join(file),
            line: record.line,
            column: 7,
        }));
    }
    let site = super::runtime_path(site)?;
    let adapter = super::runtime_path(adapter)?;
    let locations = [interpreter, adapter, site, python];
    if locations.iter().any(|s| s.chars().any(|c| c.is_control())) {
        return Err("Python runtime path or pin contains control characters".into());
    }
    let mut ct = String::from(
        "// Generated by Carrot from verified Python wheel declarations. Do not edit.\nuse python.Module\n",
    );
    if !classes.is_empty() {
        ct.push_str("use python.Session as CarrotPythonSession\nuse std.time.Duration\n");
    }
    if let Some(file) = &origin {
        let _ = writeln!(ct, "// Declarations: {file}");
    }
    for reason in skipped.iter().take(100) {
        let reason = reason.chars().filter(|c| !c.is_control()).take(240).collect::<String>();
        let _ = writeln!(ct, "// Skipped {reason}");
    }
    let header_at = ct.len();
    ct.push_str(
        "\npriv struct CarrotPythonCall<T>: Serialize {\n    name: String,\n    arguments: T,\n}\n\n\
        /// Call a public module function with an explicit input and output schema.\n\
        /// A record is passed as keywords; a list is passed positionally. Requires trusted wheel code.\n\
        fn call<I: Serialize, O: Deserialize>(name: str, input: I): Result<O> {\n\
            let carrot_module = distribution()?\n\
            let request = CarrotPythonCall<I> { name: name.to_string(), arguments: input }\n\
            carrot_module.function<CarrotPythonCall<I>, O>(\"carrot_dynamic_call\")?.call_with_timeout(&request, Module.distribution_timeout()?)\n\
        }\n");
    let mut generated_unions = BTreeMap::new();
    for record in records.values() {
        for (_, t) in &record.fields {
            unions::collect(t, &mut generated_unions);
        }
    }
    for f in defs.values().filter_map(Option::as_ref) {
        unions::collect(&f.output, &mut generated_unions);
        for p in &f.args {
            unions::collect(&p.t, &mut generated_unions);
        }
    }
    for class in classes.values() {
        handles::collect_unions(class, &mut generated_unions);
    }
    unions::emit(&mut ct, generated_unions);
    let mut py = include_str!("adapter.py").to_owned();
    let _ = writeln!(py, "\n_module_name = {}", literal(module));
    py.push_str("_records = {\n");
    for record in records.values() {
        let _ = writeln!(
            ct,
            "\n/// Value type projected from the Python declaration. Object identity is not retained.\nstruct {}: Serialize, Deserialize {{",
            record.name
        );
        let _ = writeln!(py, "    {}: ({}, (", literal(&record.name), literal(record.kind.wire()));
        for (field, ty) in &record.fields {
            let _ = writeln!(ct, "    {field}: {},", ty.ct());
            let _ = writeln!(py, "        ({}, {}),", literal(field), ty.py());
        }
        ct.push_str("}\n");
        py.push_str("    )),\n");
    }
    py.push_str("}\n");
    for (i, f) in defs.values().filter_map(Option::as_ref).enumerate() {
        let ident = format!("CarrotWheelArgs{i}");
        let mut fields = Vec::new();
        let mut params = Vec::new();
        let mut field_init = Vec::new();
        let first_default = f.args.iter().rposition(|p| p.default.is_none()).map_or(0, |i| i + 1);
        for (i, p) in f.args.iter().enumerate() {
            field_init.push(p.name.clone());
            fields.push(format!("    {}: {},\n", p.name, p.t.ct()));
            let param = format!("{}: {}", p.name, p.t.ct());
            params.push(if i >= first_default { format!("{param} = {}", p.default.as_ref().unwrap()) } else { param });
        }
        let _ = writeln!(ct, "\npriv struct {ident}: Serialize {{\n{}}}\n", fields.concat());
        for line in &f.docs {
            let _ = writeln!(ct, "/// {line}");
        }
        let _ = writeln!(ct, "/// Python callable from `{module}`. This call starts an isolated worker.");
        let call_name = format!("carrot_typed_call_{i}");
        let output = if matches!(f.output, Ty::None) { "bool".into() } else { f.output.ct() };
        let _ = write!(
            ct,
            "fn {}({}): Result<{}> {{\n    let carrot_module = distribution()?\n    let carrot_input = {ident} {{ {} }}\n",
            f.name,
            params.join(", "),
            f.output.ct(),
            field_init.join(", ")
        );
        if matches!(f.output, Ty::None) {
            ct.push_str("    let _carrot_done = ");
        } else {
            ct.push_str("    ");
        }
        let _ = write!(
            ct,
            "carrot_module.function<{ident}, {output}>(\"{call_name}\")?.call_with_timeout(&carrot_input, Module.distribution_timeout()?)"
        );
        if matches!(f.output, Ty::None) {
            ct.push_str("?\n    Result.Ok(())");
        }
        ct.push_str("\n}\n");

        let kwargs = f.args.iter().map(|p| format!("{}=None", p.name)).collect::<Vec<_>>();
        let _ = writeln!(py, "\ndef {call_name}({}):", kwargs.join(", "));
        let args = f
            .args
            .iter()
            .map(|p| {
                format!(
                    "{}convert({}, {}, False)",
                    if p.positional { String::new() } else { format!("{}=", p.name) },
                    p.t.py(),
                    p.name
                )
            })
            .collect::<Vec<_>>();
        if f.constant {
            let _ = writeln!(py, "    output = get_constant({})", literal(&f.python_name));
        } else {
            let _ = writeln!(py, "    output = get_callable({})({})", literal(&f.python_name), args.join(", "));
        }
        if f.coroutine {
            py.push_str("    output = asyncio.run(output)\n");
        }
        let _ = writeln!(py, "    return convert({}, output, True)", f.output.py());
    }
    handles::emit(&classes, &mut ct, &mut py);
    let mut header = String::new();
    let bundle = bundle.map(|(alias, graph)| {
        format!("pypi-{alias}-{}", super::digest(format!("{graph}:{}", super::digest(py.as_bytes())).as_bytes()))
    });
    if let Some(id) = bundle.as_ref() {
        let adapter_key = carrot_literal(&format!("carrot.foreign/{id}/adapter.py"));
        let site_key = carrot_literal(&format!("carrot.foreign/{id}/site"));
        let _ = writeln!(
            header,
            "\nuse std.path.executable_resource\n\n/// Executable-relative resource key for the pinned, isolated wheel import root.\nfn python_import_path(): str {{ {site_key} }}"
        );
        let _ = writeln!(
            header,
            "\n/// Absolute path of this application's isolated wheel payload.\nfn python_runtime_import_path(): Result<String> {{ Result.Ok(executable_resource(python_import_path())?.as_str().to_string()) }}"
        );
        let _ = writeln!(
            header,
            "\n/// Open the exact pinned CPython runtime with the executable's isolated dependency wheels.\nfn distribution(): Result<Module> {{\n    let adapter = executable_resource({adapter_key})?\n    let site = python_runtime_import_path()?\n    Module.open_distribution({}, adapter.as_str(), site.as_str(), {})\n}}",
            carrot_literal(interpreter),
            carrot_literal(python)
        );
    } else {
        let _ = writeln!(
            header,
            "\n/// Open the exact pinned CPython runtime with the isolated dependency wheels.\nfn distribution(): Result<Module> {{\n    Module.open_distribution({}, {}, {}, {})\n}}",
            carrot_literal(interpreter),
            carrot_literal(adapter),
            carrot_literal(site),
            carrot_literal(python)
        );
        let _ = writeln!(
            header,
            "\n/// Directory containing the verified, isolated wheel import root.\nfn python_import_path(): str {{ {} }}",
            carrot_literal(site)
        );
        header.push_str("\n/// Absolute path to the locked wheel import root.\nfn python_runtime_import_path(): Result<String> { Result.Ok(python_import_path().to_string()) }\n");
    }
    ct.insert_str(header_at, &header);
    Ok(Generated { source: ct, adapter: py, origin, origins, bundle })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_typed_signature_and_nested_optional() {
        let f = signature(
            "def greet(name: str, /, *, age: typing.Optional[int], data: list[dict[str, bytes]]) -> str: ...",
            &BTreeSet::new(),
        )
        .unwrap();
        assert_eq!(f.name, "greet");
        assert_eq!(f.args[1].t.ct(), "Option<i64>");
        assert_eq!(f.args[2].t.ct(), "List<Map<String, List<u8>>>");
        assert!(f.args[0].positional);
        assert!(!f.args[1].positional);
    }
    #[test]
    fn definitions_bind_explicit_overloads_and_capture_documentation() {
        let (f, skips) = definitions(
            "def main(\n    name: str,  # documented\n) -> None:\n    \"\"\"Does a thing.\n    More help.\n    \"\"\"\n    def nested() -> str: ...\n@overload\ndef other(x: str) -> str: ...\ndef other(x: int) -> int: ...\ndef bad(x: Any) -> Any: ...",
            &BTreeSet::new(),
        );
        assert_eq!(f["main"].as_ref().unwrap().docs, ["Does a thing.", "More help."]);
        assert!(!f.contains_key("nested"));
        assert_eq!((f["main"].as_ref().unwrap().line, f["main"].as_ref().unwrap().column), (1, 5));
        assert_eq!(f["other_by_string"].as_ref().unwrap().python_name, "other");
        assert!(!f.contains_key("other"));
        assert_eq!(skips.len(), 1);
    }
    #[test]
    fn union_selects_exact_distinct_wire_shapes_and_flattens_nulls() {
        let known = BTreeSet::new();
        let union = parse_type("str | int | None", 0, &known).unwrap();
        assert_eq!(union.ct(), "Option<PyUnionIntOrString>");
        assert_eq!(union.py(), "('optional', ('union', ((\"Int\", ('int',)), (\"String\", ('str',)))))");
        assert_eq!(
            parse_type("typing.Union[typing.Optional[typing.Union[int, str]], bool]", 0, &known).unwrap().ct(),
            "Option<PyUnionBoolOrIntOrString>"
        );
        assert!(parse_type("list[int] | list[str]", 0, &known).is_err());
        assert!(parse_type("str | object", 0, &known).is_err());
        assert!(parse_type("str | bytes | int | bool | float | list[int] | dict[str,int]", 0, &known).is_err());
    }

    #[test]
    fn overloads_never_pick_a_return_type_for_an_indistinguishable_declaration() {
        let (f, notes) = definitions(
            "@overload\ndef format(v: int) -> str: ...\n@overload\ndef format(v: int) -> bytes: ...\n@overload\ndef format(v: str) -> str: ...\ndef format(v: int|str): pass\n",
            &BTreeSet::new(),
        );
        assert!(!f.contains_key("format_by_int"));
        assert!(!f.contains_key("format"));
        assert_eq!(f["format_by_string"].as_ref().unwrap().line, 6);
        assert!(notes.iter().any(|note| note.contains("same argument types")));
    }

    #[test]
    fn collections_preserve_python_kinds_and_bound_serde_shapes() {
        let known = BTreeSet::new();
        assert_eq!(parse_type("tuple[int,str,bytes]", 0, &known).unwrap().ct(), "(i64, String, List<u8>)");
        assert_eq!(parse_type("tuple[int,...]", 0, &known).unwrap().py(), "('tuple_of', ('int',))");
        assert_eq!(parse_type("typing.FrozenSet[str]", 0, &known).unwrap().py(), "('frozenset', ('str',))");
        assert!(parse_type("tuple[int,int,int,int,int]", 0, &known).is_err());
        assert!(parse_type("list[int]|tuple[int,...]", 0, &known).is_err());
        assert!(parse_type("set[list[int]]", 0, &known).is_err());
        let alternatives = parse_type("set[int] | list[int]", 0, &known).unwrap();
        assert!(alternatives.ct().starts_with("PyUnionListOrSet"));
    }

    #[test]
    fn constants_are_explicit_and_never_shadow_a_callable() {
        let source = "MAX_LIMIT: Final[int] = do_not_evaluate()\nNESTED: typing.Final[tuple[int,str]] = ...\nDYNAMIC: int = 0\nCLASH: Final[int] = 2\ndef get_clash() -> str: ...\n";
        let (f, notes) = definitions(source, &BTreeSet::new());
        assert!(f["get_max_limit"].as_ref().unwrap().constant);
        assert_eq!(f["get_nested"].as_ref().unwrap().output.ct(), "(i64, String)");
        assert!(!f["get_clash"].as_ref().unwrap().constant);
        assert!(!f.contains_key("get_dynamic"));
        assert!(notes.iter().any(|note| note.contains("conflicts")));
    }

    #[test]
    fn runtime_paths_keep_windows_namespace_and_escape_workspace_braces() {
        let path = format!(r"\\?\C:\agent\{{work}}\{}\site", "x".repeat(252));
        let adapter = format!("{path}\\adapter.py");
        let generated =
            generate("demo", &BTreeMap::new(), Path::new(&path), Path::new(&adapter), "", "3.12.16", None).unwrap();
        assert!(path.len() > 260);
        let escaped_site = literal(&path).replace("{work}", "{{work}}");
        assert!(generated.source.contains(&escaped_site));
        let escaped_adapter = literal(&adapter).replace("{work}", "{{work}}");
        assert!(generated.source.contains(&escaped_adapter));
        assert!(escaped_site.contains(r"\\\\?\\C:"));
    }

    #[test]
    fn inline_sources_require_pep561_and_stubs_win() {
        let mut files = BTreeMap::from([("alpha/__init__.py".to_owned(), b"def foo() -> int: ...".to_vec())]);
        assert!(select("alpha", &files).unwrap().is_none());
        files.insert("alpha/py.typed".into(), Vec::new());
        assert_eq!(select("alpha", &files).unwrap().unwrap().0, "alpha/__init__.py");
        files.insert("alpha-stubs/__init__.pyi".into(), b"def foo() -> str: ...".to_vec());
        assert_eq!(select("alpha", &files).unwrap().unwrap().0, "alpha-stubs/__init__.pyi");
    }
}
