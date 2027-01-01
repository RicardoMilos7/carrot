//! Static symbol-graph projection to a bounded JSON-over-C ABI. Only known
//! value shapes, simple enums and opaque owned handles are emitted. No Swift
//! API signatures are inferred from source text, and no function is called
//! while discovering declarations.

use carrot_lsp::json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;

#[derive(Clone, Debug)]
enum Ty {
    Scalar(&'static str, &'static str),
    Data,
    Array(Box<Ty>),
    Optional(Box<Ty>),
    Enum(String),
    Handle(String),
    Unit,
}

impl Ty {
    fn carrot(&self) -> String {
        match self {
            Self::Scalar(carrot, _) => (*carrot).into(),
            Self::Data => "List<u8>".into(),
            Self::Array(t) => format!("List<{}>", t.carrot()),
            Self::Optional(t) => format!("Option<{}>", t.carrot()),
            Self::Enum(name) | Self::Handle(name) => name.clone(),
            Self::Unit => "()".into(),
        }
    }

    fn carrot_arg(&self) -> String {
        if let Self::Handle(name) = self { format!("&{name}") } else { self.carrot() }
    }

    fn carrot_wire(&self) -> String {
        match self {
            Self::Enum(_) => "u32".into(),
            Self::Handle(_) => "u64".into(),
            Self::Unit => "bool".into(),
            _ => self.carrot(),
        }
    }

    fn swift_wire(&self) -> String {
        match self {
            Self::Scalar(_, swift) => (*swift).into(),
            Self::Data => "[UInt8]".into(),
            Self::Array(t) => format!("[{}]", t.swift_wire()),
            Self::Optional(t) => format!("{}?", t.swift_wire()),
            Self::Enum(_) => "UInt32".into(),
            Self::Handle(_) => "UInt64".into(),
            Self::Unit => "Bool".into(),
        }
    }

    fn swift_native(&self, module: &str) -> String {
        match self {
            Self::Scalar(_, swift) => (*swift).into(),
            Self::Data => "Data".into(),
            Self::Array(t) => format!("[{}]", t.swift_native(module)),
            Self::Optional(t) => format!("{}?", t.swift_native(module)),
            Self::Enum(n) | Self::Handle(n) => format!("{module}.{n}"),
            Self::Unit => "Void".into(),
        }
    }

    fn plain(&self) -> bool {
        match self {
            Self::Scalar(..) | Self::Data => true,
            Self::Array(t) | Self::Optional(t) => t.plain(),
            _ => false,
        }
    }

    fn swift_input(&self, value: &str, module: &str) -> String {
        match self {
            Self::Data => format!("Data({value})"),
            Self::Array(t) if !t.is_wire_identity() => format!("{value}.map {{ {} }}", t.swift_input("$0", module)),
            Self::Optional(t) if !t.is_wire_identity() => format!("{value}.map {{ {} }}", t.swift_input("$0", module)),
            Self::Enum(name) => format!("try decode_{name}({value})"),
            Self::Handle(name) => format!("try SwiftHandles.shared.read({value}, {module}.{name}.self)"),
            _ => value.into(),
        }
    }

    fn swift_output(&self, value: &str) -> String {
        match self {
            Self::Data => format!("[UInt8]({value})"),
            Self::Array(t) if !t.is_wire_identity() => format!("{value}.map {{ {} }}", t.swift_output("$0")),
            Self::Optional(t) if !t.is_wire_identity() => format!("{value}.map {{ {} }}", t.swift_output("$0")),
            Self::Enum(name) => format!("try encode_{name}({value})"),
            Self::Handle(_) => format!("try SwiftHandles.shared.insert({value})"),
            Self::Unit => "true".into(),
            _ => value.into(),
        }
    }

    fn is_wire_identity(&self) -> bool {
        match self {
            Self::Scalar(..) => true,
            Self::Array(t) | Self::Optional(t) => t.is_wire_identity(),
            _ => false,
        }
    }

    fn carrot_input(&self, value: &str) -> String {
        match self {
            Self::Enum(name) => format!("{}({value})", enum_helper("encode", name)),
            Self::Handle(_) => format!("{value}.id"),
            _ => value.into(),
        }
    }

    fn carrot_result(&self, invoke: &str) -> String {
        match self {
            Self::Enum(name) => format!("{}({invoke}?)", enum_helper("decode", name)),
            Self::Handle(name) => format!("Result.Ok({name} {{ id: {invoke}? }})"),
            Self::Unit => format!("let _ = {invoke}?\n        Result.Ok(())"),
            _ => invoke.into(),
        }
    }
}

#[derive(Clone, Debug)]
enum Nominal {
    Handle,
    Enum(Vec<String>),
}

#[derive(Clone)]
struct Parameter {
    label: String,
    name: String,
    ty: Ty,
}

#[derive(Clone)]
enum CallKind {
    Free,
    Static(String),
    Init(String),
    Method(String),
    PropertyGet(String),
    PropertySet(String),
    StaticPropertyGet(String),
}

impl CallKind {
    fn owner(&self) -> Option<&str> {
        match self {
            Self::Free => None,
            Self::Static(name)
            | Self::Init(name)
            | Self::Method(name)
            | Self::PropertyGet(name)
            | Self::PropertySet(name)
            | Self::StaticPropertyGet(name) => Some(name),
        }
    }
    fn receiver(&self) -> bool {
        matches!(self, Self::Method(_) | Self::PropertyGet(_) | Self::PropertySet(_))
    }
}

#[derive(Clone)]
struct Call {
    kind: CallKind,
    swift_name: String,
    carrot_name: String,
    parameters: Vec<Parameter>,
    result: Ty,
    throws: bool,
    doc: Option<String>,
    origin: Option<(PathBuf, u32, u32)>,
}

pub(super) struct Generated {
    pub carrot: String,
    pub swift: String,
    pub notes: Vec<String>,
    pub origins: Vec<super::super::Origin>,
}

fn ascii_ident(name: &str) -> bool {
    name.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.len() <= 96
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn snake_case(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut result = String::new();
    for (i, &c) in bytes.iter().enumerate() {
        if c.is_ascii_uppercase()
            && i > 0
            && (bytes[i - 1].is_ascii_lowercase()
                || bytes[i - 1].is_ascii_digit()
                || (bytes[i - 1].is_ascii_uppercase() && bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase)))
            && !result.ends_with('_')
        {
            result.push('_');
        }
        result.push(char::from(c.to_ascii_lowercase()));
    }
    result
}
fn carrot_ident(name: &str) -> String {
    let name = snake_case(name);
    if carrot_syntax::token::TokenKind::keyword(&name).is_some() || matches!(name.as_str(), "self" | "new" | "drop") {
        format!("swift_{name}")
    } else {
        name
    }
}
fn enum_helper(prefix: &str, name: &str) -> String {
    let digest = carrot_sha256::hex(name.as_bytes());
    format!("{prefix}_{}_{}", snake_case(name), &digest[..8])
}

fn strings(json: &Json) -> Vec<String> {
    json.as_array().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()
}

fn fragments(json: &Json) -> String {
    json.as_array().iter().filter_map(|f| f.get("spelling").as_str()).collect()
}

fn kind(symbol: &Json) -> &str {
    symbol.at(&["kind", "identifier"]).as_str().unwrap_or("")
}

fn args_and_name(spelling: &str) -> Option<(String, Vec<String>)> {
    let (base, labels) = spelling.split_once('(')?;
    let labels = labels.strip_suffix(')')?;
    if !ascii_ident(base) {
        return None;
    }
    let labels = if labels.is_empty() {
        Vec::new()
    } else {
        labels.strip_suffix(':')?.split(':').map(str::to_string).collect::<Vec<_>>()
    };
    if labels.iter().any(|label| !ascii_ident(label)) {
        return None;
    }
    Some((base.into(), labels))
}

fn parse_type(text: &str, nominals: &BTreeMap<String, Nominal>) -> Option<Ty> {
    let text = text.trim();
    if let Some(inner) = text.strip_suffix('?') {
        let t = parse_type(inner, nominals)?;
        return t.plain().then(|| Ty::Optional(Box::new(t)));
    }
    if let Some(inner) = text.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        let t = parse_type(inner, nominals)?;
        return t.plain().then(|| Ty::Array(Box::new(t)));
    }
    let scalar = match text {
        "Int8" => Some(("i8", "Int8")),
        "Int16" => Some(("i16", "Int16")),
        "Int32" => Some(("i32", "Int32")),
        "Int64" | "Int" => Some(("i64", if text == "Int" { "Int" } else { "Int64" })),
        "UInt8" => Some(("u8", "UInt8")),
        "UInt16" => Some(("u16", "UInt16")),
        "UInt32" => Some(("u32", "UInt32")),
        "UInt64" | "UInt" => Some(("u64", if text == "UInt" { "UInt" } else { "UInt64" })),
        "Float" => Some(("f32", "Float")),
        "Double" => Some(("f64", "Double")),
        "Bool" => Some(("bool", "Bool")),
        "String" => Some(("String", "String")),
        _ => None,
    };
    if let Some((a, b)) = scalar {
        return Some(Ty::Scalar(a, b));
    }
    if text == "Data" {
        return Some(Ty::Data);
    }
    if matches!(text, "()" | "Void" | "") {
        return Some(Ty::Unit);
    }
    match nominals.get(text)? {
        Nominal::Handle => Some(Ty::Handle(text.into())),
        Nominal::Enum(_) => Some(Ty::Enum(text.into())),
    }
}

/// A precise symbol identifier is a stronger witness than a spelling. A type
/// imported from another module must never masquerade as Swift's scalar just
/// because it has the same short name.
fn checked_type(
    json: &Json,
    strip_name: bool,
    nominals: &BTreeMap<String, Nominal>,
    ids: &BTreeMap<String, String>,
) -> Option<Ty> {
    let full = fragments(json);
    let text = if strip_name { full.split_once(':')?.1 } else { full.as_str() };
    let ty = parse_type(text, nominals)?;
    for frag in json.as_array().iter().filter(|f| f.get("kind").as_str() == Some("typeIdentifier")) {
        let spelling = frag.get("spelling").as_str()?;
        let precise = frag.get("preciseIdentifier").as_str()?;
        let standard = match spelling {
            "String" => precise == "s:SS",
            "Bool" => precise == "s:Sb",
            "Int" => precise == "s:Si",
            "UInt" => precise == "s:Su",
            "Float" => precise == "s:Sf",
            "Double" => precise == "s:Sd",
            "Void" => precise.starts_with("s:"),
            "Int8" | "Int16" | "Int32" | "Int64" | "UInt8" | "UInt16" | "UInt32" | "UInt64" => {
                precise == format!("s:s{}{spelling}V", spelling.len())
            }
            "Data" => precise == "s:20FoundationEssentials4DataV" || precise == "s:10Foundation4DataV",
            _ => ids.get(spelling).is_some_and(|expected| expected == precise),
        };
        if !standard {
            return None;
        }
    }
    Some(ty)
}

fn origin(symbol: &Json) -> Option<(PathBuf, u32, u32)> {
    let uri = symbol.at(&["location", "uri"]).as_str()?;
    let path = super::super::file_url_path(uri).ok()?;
    let line = symbol.at(&["location", "position", "line"]).as_u32()?.checked_add(1)?;
    let column = symbol.at(&["location", "position", "character"]).as_u32()?.checked_add(1)?;
    Some((path, line, column))
}

fn doc(symbol: &Json) -> Option<String> {
    let text = symbol
        .at(&["docComment", "lines"])
        .as_array()
        .iter()
        .filter_map(|n| n.get("text").as_str())
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    // Generated docs are prose only; don't turn a dependency's fenced code
    // or control characters into executable documentation tests.
    Some(text.chars().filter(|c| !c.is_control()).take(200).collect())
}

pub(super) fn generate(module: &str, json: &Json, prefix: &str) -> Result<Generated, String> {
    if !ascii_ident(module) || !ascii_ident(prefix) {
        return Err("unsupported Swift module or generated ABI prefix".into());
    }
    if json.at(&["module", "name"]).as_str() != Some(module) {
        return Err("Swift symbol graph module mismatch".into());
    }
    let symbols = json.get("symbols").as_array();
    if symbols.len() > 32768 {
        return Err("Swift symbol graph exceeds the declaration limit".into());
    }
    let mut nominals = BTreeMap::new();
    let mut ids = BTreeMap::new();
    let mut notes = Vec::new();
    for symbol in symbols {
        let path = strings(symbol.get("pathComponents"));
        let [name] = path.as_slice() else {
            continue;
        };
        let declaration = fragments(symbol.get("declarationFragments"));
        if !ascii_ident(name)
            || matches!(name.as_str(), "SwiftError" | "String" | "Data" | "Result" | "Option" | "List")
            || name.starts_with("Args")
            || name.contains('_')
            || !name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            || !symbol.get("swiftGenerics").is_null()
            || declaration.contains('<')
        {
            if matches!(kind(symbol), "swift.struct" | "swift.class" | "swift.enum") {
                notes.push(format!("Skipped unsupported generic or named Swift type {name}"));
            }
            continue;
        }
        let nominal = match kind(symbol) {
            "swift.class" | "swift.struct" => Nominal::Handle,
            "swift.enum" => {
                let mut cases = Vec::new();
                let mut complex = false;
                for child in symbols.iter().filter(|s| kind(s) == "swift.enum.case") {
                    let child_path = strings(child.get("pathComponents"));
                    if let [owner, case] = child_path.as_slice()
                        && owner == name
                    {
                        let declaration = fragments(child.get("declarationFragments"));
                        if !ascii_ident(case) || declaration != format!("case {case}") {
                            complex = true;
                        } else {
                            cases.push(case.clone());
                        }
                    }
                }
                cases.sort();
                cases.dedup();
                if complex
                    || cases.is_empty()
                    || cases.iter().any(|case| !upper(case).as_bytes().first().is_some_and(u8::is_ascii_uppercase))
                    || cases.iter().map(|case| upper(case)).collect::<BTreeSet<_>>().len() != cases.len()
                {
                    notes.push(format!("Skipped complex or empty Swift enum {name}"));
                    continue;
                }
                Nominal::Enum(cases)
            }
            "swift.actor" | "swift.protocol" => {
                notes.push(format!("Skipped unsupported Swift {} {name}", kind(symbol)));
                continue;
            }
            _ => continue,
        };
        let id = symbol.at(&["identifier", "precise"]).as_str().ok_or("Swift nominal symbol missing identifier")?;
        ids.insert(name.clone(), id.to_owned());
        nominals.insert(name.clone(), nominal);
    }

    let mut calls = Vec::new();
    for symbol in symbols {
        let ty = kind(symbol);
        if !matches!(
            ty,
            "swift.func"
                | "swift.method"
                | "swift.type.method"
                | "swift.init"
                | "swift.property"
                | "swift.type.property"
        ) {
            continue;
        }
        let path = strings(symbol.get("pathComponents"));
        let declaration = fragments(symbol.get("declarationFragments"));
        let unsupported = !symbol.get("swiftGenerics").is_null()
            || declaration.contains(" async")
            || declaration.contains(" rethrows")
            || declaration.contains(" borrowing ")
            || declaration.contains(" consuming ")
            || declaration.contains(" inout ")
            || declaration.contains(" variadic")
            || declaration.contains("...")
            || declaration.contains("@available")
            || declaration.starts_with("init?")
            || symbol
                .get("availability")
                .as_array()
                .iter()
                .any(|a| a.get("isUnconditionallyUnavailable").as_bool() == Some(true));
        let parsed = if unsupported { None } else { parse_call(symbol, &path, &declaration, &nominals, &ids) };
        match parsed {
            Some(mut calls_for_symbol) => calls.append(&mut calls_for_symbol),
            None => notes.push(format!("Skipped unsupported Swift declaration {}", path.join("."))),
        }
    }
    if calls.is_empty() {
        return Err("Swift library has no supported public ABI functions or members".into());
    }
    // Sort by complete signature so overload names and dispatch IDs are stable
    // even if the Swift symbol graph changes its enumeration order.
    calls.sort_by_key(|c| {
        (
            c.kind.owner().unwrap_or("").to_owned(),
            c.carrot_name.clone(),
            c.parameters.iter().map(|p| p.ty.carrot()).collect::<Vec<_>>(),
            c.parameters.iter().map(|p| p.label.clone()).collect::<Vec<_>>(),
            c.result.carrot(),
            c.origin.clone(),
        )
    });
    let mut used = BTreeSet::new();
    for (name, nominal) in &nominals {
        used.insert((String::new(), name.clone()));
        if matches!(nominal, Nominal::Enum(_)) {
            used.insert((String::new(), enum_helper("encode", name)));
            used.insert((String::new(), enum_helper("decode", name)));
        }
    }
    for name in ["invoke", "SwiftError"] {
        used.insert((String::new(), name.into()));
    }

    for call in &mut calls {
        let owner = call.kind.owner().unwrap_or("").to_owned();
        if !used.insert((owner.clone(), call.carrot_name.clone())) {
            let base = call.carrot_name.clone();
            let mut suffix = 2;
            while !used.insert((owner.clone(), format!("{base}_{suffix}"))) {
                suffix += 1;
            }
            call.carrot_name = format!("{base}_{suffix}");
        }
    }

    let mut carrot = CARROT_HEADER.replace("@PREFIX@", prefix);
    let mut swift = SWIFT_HEADER.replace("@MODULE@", module);
    let mut origins = Vec::new();
    let mut args_defs = String::new();
    let mut routes = String::new();
    let mut methods = BTreeMap::<String, String>::new();

    for (name, nominal) in &nominals {
        match nominal {
            Nominal::Handle => {
                let _ = writeln!(
                    carrot,
                    "\n/// An owned opaque Swift {name}. Dropping it releases its retained value exactly once.\nstruct {name} {{ priv id: u64 }}"
                );
                let _ = writeln!(
                    carrot,
                    "{name} : Drop {{\n    fn drop(&mut self) {{\n        unsafe {{ {prefix}_release(self.id) }}\n    }}\n}}"
                );
            }
            Nominal::Enum(cases) => {
                let variants = cases.iter().map(|case| upper(case)).collect::<Vec<_>>();
                let _ = writeln!(
                    carrot,
                    "\n/// The simple cases of Swift {name}, not its raw integer representation.\nenum {name} : Copy, Clone, Eq, Debug {{ {} }}",
                    variants.join(", ")
                );
                let _ = writeln!(
                    carrot,
                    "priv fn {}(value: {name}): u32 {{\n    match value {{",
                    enum_helper("encode", name)
                );
                let _ = writeln!(
                    swift,
                    "private func decode_{name}(_ value: UInt32) throws -> {module}.{name} {{\n    switch value {{"
                );
                for (i, case) in cases.iter().enumerate() {
                    let _ = writeln!(carrot, "        {name}.{} => {i},", upper(case));
                    let _ = writeln!(swift, "    case {i}: return .\x60{case}\x60");
                }
                carrot.push_str("    }\n}\n");
                swift.push_str("    default: throw BridgeFault.invalid\n    }\n}\n");
                let _ = writeln!(
                    carrot,
                    "priv fn {}(value: u32): Result<{name}, SwiftError> {{\n    match value {{",
                    enum_helper("decode", name)
                );
                let _ = writeln!(
                    swift,
                    "private func encode_{name}(_ value: {module}.{name}) throws -> UInt32 {{\n    switch value {{"
                );
                for (i, case) in cases.iter().enumerate() {
                    let _ = writeln!(carrot, "        {i} => Result.Ok({name}.{}),", upper(case));
                    let _ = writeln!(swift, "    case .\x60{case}\x60: return {i}");
                }
                carrot.push_str(
                    "        _ => Result.Err(SwiftError.Protocol(\"invalid enum value\".to_string())),\n    }\n}\n",
                );
                swift.push_str("    @unknown default: throw BridgeFault.invalid\n    }\n}\n");
            }
        }
    }

    for (index, call) in calls.iter().enumerate() {
        let id = index + 1;
        let mut fields = Vec::new();
        let mut sfields = Vec::new();
        let mut args = Vec::new();
        let mut params = Vec::new();
        let mut actual = Vec::new();
        if call.kind.receiver() {
            params.push("&mut self".into());
            fields.push("handle: u64".to_string());
            sfields.push("let handle: UInt64".to_string());
            args.push("handle: self.id".to_string());
        }
        let mut parameter_names = BTreeSet::new();
        parameter_names.insert("self".to_owned());
        for (i, p) in call.parameters.iter().enumerate() {
            let mut parameter = carrot_ident(&p.name);
            if !ascii_ident(&parameter) || !parameter_names.insert(parameter.clone()) {
                parameter = format!("p{i}");
                while !parameter_names.insert(parameter.clone()) {
                    parameter.push('_');
                }
            }

            fields.push(format!("p{i}: {}", p.ty.carrot_wire()));
            sfields.push(format!("let p{i}: {}", p.ty.swift_wire()));
            args.push(format!("p{i}: {}", p.ty.carrot_input(&parameter)));
            params.push(format!("{parameter}: {}", p.ty.carrot_arg()));
            let value = p.ty.swift_input(&format!("request.p{i}"), module);
            actual.push(if p.label == "_" { value } else { format!("\x60{}\x60: {value}", p.label) });
        }
        let _ = writeln!(args_defs, "priv struct Args{id} : Serialize {{ {} }}", fields.join(", "));
        let _ = writeln!(swift, "private struct Args{id}: Decodable {{ {} }}", sfields.join("; "));
        let mut output = String::new();
        let _ = writeln!(
            output,
            "    /// {}",
            call.doc.as_deref().unwrap_or("Calls the bound Swift API through its typed native shim.")
        );
        let _ = writeln!(
            output,
            "    fn {}({}): Result<{}, SwiftError> {{",
            call.carrot_name,
            params.join(", "),
            call.result.carrot()
        );
        let invoke =
            format!("invoke<Args{id}, {}>({id}, Args{id} {{ {} }})", call.result.carrot_wire(), args.join(", "));
        let _ = writeln!(output, "        {}\n    }}", call.result.carrot_result(&invoke));
        if let Some(owner) = call.kind.owner() {
            methods.entry(owner.into()).or_default().push_str(&output);
        } else {
            // Top-level functions are not indented.
            carrot.push_str(
                &output.lines().map(|line| line.strip_prefix("    ").unwrap_or(line)).collect::<Vec<_>>().join("\n"),
            );
            carrot.push('\n');
        }

        if let Some((path, line, col)) = &call.origin {
            let item = call
                .kind
                .owner()
                .map_or_else(|| call.carrot_name.clone(), |owner| format!("{owner}.{}", call.carrot_name));
            origins.push(super::super::Origin { item, path: path.clone(), line: *line, column: *col });
        }
        let try_call = if call.throws { "try " } else { "" };
        let actual = actual.join(", ");
        let method = format!("\x60{}\x60", call.swift_name);
        let expression = match &call.kind {
            CallKind::Free => format!("{try_call}{module}.{method}({actual})"),
            CallKind::Static(owner) => format!("{try_call}{module}.{owner}.{method}({actual})"),
            CallKind::Init(owner) => format!("{try_call}{module}.{owner}({actual})"),
            CallKind::Method(owner) => format!(
                "try SwiftHandles.shared.withValue(request.handle, {module}.{owner}.self) {{ receiver in {try_call}receiver.{method}({actual}) }}"
            ),
            CallKind::StaticPropertyGet(owner) => format!("{module}.{owner}.{method}"),
            CallKind::PropertyGet(owner) => format!(
                "try SwiftHandles.shared.withValue(request.handle, {module}.{owner}.self) {{ receiver in receiver.{method} }}"
            ),
            CallKind::PropertySet(owner) => format!(
                "try SwiftHandles.shared.withValue(request.handle, {module}.{owner}.self) {{ receiver in receiver.{method} = {} }}",
                call.parameters[0].ty.swift_input("request.p0", module)
            ),
        };
        let _ = writeln!(routes, "        case {id}:\n            let request = try decode(Args{id}.self, packet)");
        if matches!(call.result, Ty::Unit) {
            let _ = writeln!(routes, "            {expression}\n            response = try encoder.encode(true)");
        } else {
            let _ = writeln!(
                routes,
                "            let value: {} = {expression}\n            response = try encoder.encode({})",
                call.result.swift_native(module),
                call.result.swift_output("value")
            );
        }
    }

    for (name, method) in methods {
        let _ = writeln!(carrot, "\n{name} {{\n{method}}}");
    }
    carrot.push_str(&args_defs);
    swift.push_str(&SWIFT_DISPATCH.replace("@PREFIX@", prefix).replace("@ROUTES@", &routes));
    notes.sort();
    notes.dedup();
    for note in &notes {
        let cleaned = note.replace(['\n', '\r'], " ");
        let _ = writeln!(carrot, "// {cleaned}");
    }
    Ok(Generated { carrot, swift, notes, origins })
}

fn upper(value: &str) -> String {
    value
        .split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map(|first| first.to_ascii_uppercase().to_string() + chars.as_str()).unwrap_or_default()
        })
        .collect()
}

fn parse_call(
    symbol: &Json,
    path: &[String],
    declaration: &str,
    nominals: &BTreeMap<String, Nominal>,
    ids: &BTreeMap<String, String>,
) -> Option<Vec<Call>> {
    let (kind, base, labels) = match (kind(symbol), path) {
        ("swift.func", [function]) => {
            let (base, labels) = args_and_name(function)?;
            (CallKind::Free, base, labels)
        }
        ("swift.method", [owner, function]) | ("swift.type.method", [owner, function])
            if matches!(nominals.get(owner), Some(Nominal::Handle)) =>
        {
            let (base, labels) = args_and_name(function)?;
            let kind = if kind(symbol) == "swift.method" {
                CallKind::Method(owner.clone())
            } else {
                CallKind::Static(owner.clone())
            };
            (kind, base, labels)
        }
        ("swift.init", [owner, function]) if matches!(nominals.get(owner), Some(Nominal::Handle)) => {
            let (_, labels) = args_and_name(function)?;
            (CallKind::Init(owner.clone()), "create".to_string(), labels)
        }
        ("swift.property" | "swift.type.property", [owner, property])
            if matches!(nominals.get(owner), Some(Nominal::Handle)) && ascii_ident(property) =>
        {
            let full = declaration.split_once(':')?.1.trim();
            let ty_text = full.split('{').next()?.trim();
            let ty = parse_type(ty_text, nominals)?;
            let precise = symbol
                .get("declarationFragments")
                .as_array()
                .iter()
                .filter(|f| f.get("kind").as_str() == Some("typeIdentifier"))
                .cloned()
                .collect::<Vec<_>>();
            if precise.is_empty() {
                return None;
            }
            for frag in precise {
                let spelling = frag.get("spelling").as_str()?;
                let _ = checked_type(&Json::Arr(vec![frag.clone()]), false, nominals, ids)
                    .filter(|_| parse_type(spelling, nominals).is_some())?;
            }
            let is_static = kind(symbol) == "swift.type.property";
            if matches!(ty, Ty::Unit) {
                return None;
            }
            // Source graph property declaration fragments include accessor
            // keywords for read-only access. Don't write an unknown setter.
            let mut out = vec![Call {
                kind: if is_static {
                    CallKind::StaticPropertyGet(owner.clone())
                } else {
                    CallKind::PropertyGet(owner.clone())
                },
                swift_name: property.clone(),
                carrot_name: format!("get_{}", carrot_ident(property)),
                parameters: Vec::new(),
                result: ty.clone(),
                throws: false,
                doc: doc(symbol),
                origin: origin(symbol),
            }];
            if !is_static
                && declaration.starts_with("var ")
                && !full.contains("{")
                && !declaration.contains("private(set)")
            {
                out.push(Call {
                    kind: CallKind::PropertySet(owner.clone()),
                    swift_name: property.clone(),
                    carrot_name: format!("set_{}", carrot_ident(property)),
                    parameters: vec![Parameter { label: "_".into(), name: "value".into(), ty }],
                    result: Ty::Unit,
                    throws: false,
                    doc: doc(symbol),
                    origin: origin(symbol),
                });
            }
            return Some(out);
        }
        _ => return None,
    };
    let sig = symbol.get("functionSignature");
    let parameters = sig.get("parameters").as_array();
    if labels.len() != parameters.len() || parameters.len() > 32 {
        return None;
    }
    let parameters = parameters
        .iter()
        .zip(labels)
        .map(|(p, label)| {
            let ty = checked_type(p.get("declarationFragments"), true, nominals, ids)?;
            (!matches!(ty, Ty::Unit)).then_some(Parameter {
                label,
                name: p.get("name").as_str().unwrap_or("arg").into(),
                ty,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let result = if let CallKind::Init(owner) = &kind {
        Ty::Handle(owner.clone())
    } else if sig.get("returns").as_array().is_empty() {
        Ty::Unit
    } else {
        checked_type(sig.get("returns"), false, nominals, ids)?
    };
    let carrot_name = carrot_ident(&base);
    Some(vec![Call {
        kind,
        swift_name: base,
        carrot_name,
        parameters,
        result,
        throws: declaration.contains(" throws"),
        doc: doc(symbol),
        origin: origin(symbol),
    }])
}

const CARROT_HEADER: &str = r#"// Generated, bounded SwiftPM bridge. Native C ABI; do not edit.
use json
use std.encoding
use std.serialize.{Serialize, Deserialize}

/// An error from the verified native Swift library or its bounded bridge.
error enum SwiftError : Clone, Debug, Eq {
    Protocol(String) "Swift bridge: {0}",
    Thrown(String) "Swift threw: {0}",
}

c {
    fn @PREFIX@_invoke(route: u32, input: CPtr<u8>, count: usize, output: CPtr<u8>, capacity: usize, written: CPtr<usize>): i32
    fn @PREFIX@_release(id: u64)
}

priv fn invoke<A: Serialize, R: Deserialize>(route: u32, args: A): Result<R, SwiftError> {
    let encoded = match json.to_string(&args) {
        Result.Ok(v) => v,
        Result.Err(e) => return Result.Err(SwiftError.Protocol(e.to_string())),
    }
    let input = encoded.as_bytes()
    let capacity: usize = 1048576
    if input.is_empty() || input.len() > capacity {
        return Result.Err(SwiftError.Protocol("request exceeds the 1 MiB bridge budget".to_string()))
    }
    let mut output = List<u8>.with_capacity(capacity)
    for _ in 0..capacity {
        output.push(0)
    }
    let mut written: usize = 0
    let status = unsafe {
        @PREFIX@_invoke(route, (&input[0]) as CPtr<u8>, input.len(), (&mut output[0]) as CPtr<u8>, capacity, (&mut written) as CPtr<usize>)
    }
    if written > capacity {
        return Result.Err(SwiftError.Protocol("invalid response length".to_string()))
    }
    if status != 0 && status != 4 {
        return Result.Err(SwiftError.Protocol(format("native status {}", status)))
    }
    let text = match encoding.from_utf8(output.as_slice()[0..written]) {
        Result.Ok(v) => v,
        Result.Err(e) => return Result.Err(SwiftError.Protocol(e.to_string())),
    }
    if status == 4 {
        return Result.Err(SwiftError.Thrown(text))
    }
    match json.from_str<R>(text.as_str()) {
        Result.Ok(v) => Result.Ok(v),
        Result.Err(e) => Result.Err(SwiftError.Protocol(e.to_string())),
    }
}

"#;

const SWIFT_HEADER: &str = r#"// Generated SwiftPM C ABI shim. Only pinned static symbol-graph routes.
import Foundation
import @MODULE@

private enum BridgeFault: Error { case invalid, exhausted }

private final class SwiftHandles: @unchecked Sendable {
    static let shared = SwiftHandles()
    private let lock = NSRecursiveLock()
    private var next: UInt64 = 1
    private var objects: [UInt64: Any] = [:]
    func begin() { lock.lock() }
    func end() { lock.unlock() }
    func insert<T>(_ value: T) throws -> UInt64 {
        lock.lock(); defer { lock.unlock() }
        guard next != UInt64.max && objects.count < 65536 else { throw BridgeFault.exhausted }
        let id = next
        next += 1
        objects[id] = value
        return id
    }
    func read<T>(_ id: UInt64, _ type: T.Type) throws -> T {
        lock.lock(); defer { lock.unlock() }
        guard let value = objects[id] as? T else { throw BridgeFault.invalid }
        return value
    }
    func withValue<T, R>(_ id: UInt64, _ type: T.Type, _ body: (inout T) throws -> R) throws -> R {
        lock.lock(); defer { lock.unlock() }
        guard var value = objects[id] as? T else { throw BridgeFault.invalid }
        defer { objects[id] = value }
        return try body(&value)
    }
    func release(_ id: UInt64) {
        lock.lock()
        let old = objects.removeValue(forKey: id)
        lock.unlock()
        withExtendedLifetime(old) {}
    }
}

private func decode<T: Decodable>(_ type: T.Type, _ packet: Data) throws -> T {
    do { return try JSONDecoder().decode(type, from: packet) }
    catch { throw BridgeFault.invalid }
}
"#;

const SWIFT_DISPATCH: &str = r#"
@_cdecl("@PREFIX@_release")
public func carrotRelease(_ id: UInt64) {
    SwiftHandles.shared.release(id)
}

@_cdecl("@PREFIX@_invoke")
public func carrotInvoke(_ route: UInt32, _ input: UnsafePointer<UInt8>?, _ count: UInt,
                         _ output: UnsafeMutablePointer<UInt8>?, _ capacity: UInt,
                         _ written: UnsafeMutablePointer<UInt>?) -> Int32 {
    guard let written else { return 1 }
    written.pointee = 0
    // All generated callers supply 1 MiB. Check the capacity *before* running an operation
    // so a returned handle cannot be retained when an untrusted caller supplied a tiny buffer.
    guard let input, let output, count > 0, count <= 1048576, capacity == 1048576 else { return 1 }
    // A runtime may call from several native threads. Serialize dispatch so
    // opaque Swift references/struct mutation remain ordered even when passed
    // as parameters to otherwise receiver-free functions.
    SwiftHandles.shared.begin()
    defer { SwiftHandles.shared.end() }
    let packet = Data(bytes: input, count: Int(count))
    let encoder = JSONEncoder()
    do {
        let response: Data
        switch route {
@ROUTES@
        default: return 3
        }
        guard response.count <= Int(capacity) else { return 5 }
        response.copyBytes(to: output, count: response.count)
        written.pointee = UInt(response.count)
        return 0
    } catch BridgeFault.invalid {
        return 2
    } catch BridgeFault.exhausted {
        return 6
    } catch {
        let error = Data(String(describing: error).utf8)
        guard error.count <= Int(capacity) else { return 5 }
        error.copyBytes(to: output, count: error.count)
        written.pointee = UInt(error.count)
        return 4
    }
}
"#;
