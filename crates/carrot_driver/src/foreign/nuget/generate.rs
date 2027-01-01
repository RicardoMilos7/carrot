//! Emit typed Carrot wrappers from the trusted SDK helper's static metadata result.
use super::{Json, array, checked_path, json_array, json_text, portable};
use crate::foreign::Origin;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    path::Path,
};

pub(super) struct Generated {
    pub source: String,
    pub origins: Vec<Origin>,
    pub notes: Vec<String>,
}
#[derive(Clone)]
struct Shape {
    name: String,
    kind: String,
}
#[derive(Clone)]
struct Ty {
    api: String,
    wire: String,
    handle: bool,
    void: bool,
    borrowed_string: bool,
}
type Shapes = BTreeMap<(String, String), Shape>;
fn identifier(name: &str) -> bool {
    carrot_query::package::is_ident(name) && carrot_syntax::token::TokenKind::keyword(name).is_none()
}
fn reserved(name: &str) -> bool {
    matches!(
        name,
        "Session"
            | "Module"
            | "Result"
            | "Option"
            | "String"
            | "List"
            | "Map"
            | "Duration"
            | "Serialize"
            | "Deserialize"
            | "InteropError"
            | "ReleaseArgs"
            | "bool"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "f32"
            | "f64"
            | "str"
    ) || name.starts_with("NugetArgs")
}
fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut result = String::new();
    for (i, &ch) in chars.iter().enumerate() {
        if ch.is_ascii_uppercase() {
            let prev = i.checked_sub(1).map(|p| chars[p]);
            let next = chars.get(i + 1).copied();
            if !result.ends_with('_')
                && (prev.is_some_and(|p| p.is_ascii_lowercase() || p.is_ascii_digit())
                    || prev.is_some_and(|p| p.is_ascii_uppercase()) && next.is_some_and(|n| n.is_ascii_lowercase()))
            {
                result.push('_');
            }
            result.push(ch.to_ascii_lowercase());
        } else {
            result.push(ch);
        }
    }
    result
}
fn pascal(name: &str) -> String {
    let mut out = String::new();
    for part in name.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.extend(chars);
        }
    }
    if out.as_bytes().first().is_none_or(|b| !b.is_ascii_uppercase()) { format!("Nuget{out}") } else { out }
}
fn ct_string(value: &str) -> String {
    let mut result = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '\0' => result.push_str("\\0"),
            '{' => result.push_str("{{"),
            '}' => result.push_str("}}"),
            _ => result.push(ch),
        }
    }
    result.push('"');
    result
}
fn key(row: &Json, name: &str) -> Result<(String, String), String> {
    Ok((json_text(row, "assembly")?.to_owned(), json_text(row, name)?.to_owned()))
}
fn ty(row: &Json, shapes: &Shapes, depth: usize) -> Option<Ty> {
    if depth > 12 {
        return None;
    }
    let kind = row.get("kind").as_str()?;
    let name = row.get("name").as_str()?;
    let nullable = row.get("nullable").as_bool().unwrap_or(false);
    let leaf = |api: &str| Ty {
        api: api.to_owned(),
        wire: api.to_owned(),
        handle: false,
        void: false,
        borrowed_string: false,
    };
    let mut result = match kind {
        "primitive" => match name {
            "System.Void" => {
                Ty { api: "()".into(), wire: "bool".into(), handle: false, void: true, borrowed_string: false }
            }
            "System.Boolean" => leaf("bool"),
            "System.SByte" => leaf("i8"),
            "System.Byte" => leaf("u8"),
            "System.Int16" => leaf("i16"),
            "System.UInt16" => leaf("u16"),
            "System.Int32" => leaf("i32"),
            "System.UInt32" => leaf("u32"),
            "System.Int64" => leaf("i64"),
            "System.UInt64" => leaf("u64"),
            "System.Single" => leaf("f32"),
            "System.Double" => leaf("f64"),
            "System.String" => Ty { borrowed_string: true, ..leaf("String") },
            _ => return None,
        },
        "named" => {
            let shape = shapes.get(&(row.get("assembly").as_str()?.to_owned(), name.to_owned()))?;
            if matches!(shape.kind.as_str(), "handle" | "interface") {
                Ty { api: shape.name.clone(), wire: "i64".into(), handle: true, void: false, borrowed_string: false }
            } else if shape.kind == "static" {
                return None;
            } else {
                leaf(&shape.name)
            }
        }
        "array" | "generic" => {
            let args = json_array(row, "args", 2)
                .ok()?
                .iter()
                .map(|arg| ty(arg, shapes, depth + 1))
                .collect::<Option<Vec<_>>>()?;
            if args.iter().any(|arg| arg.handle || arg.void) {
                return None;
            }
            if name == "System.Nullable`1" && args.len() == 1 {
                return Some(leaf(&format!("Option<{}>", args[0].api)));
            }
            if (kind == "array"
                || matches!(
                    name,
                    "System.Collections.Generic.List`1"
                        | "System.Collections.Generic.IList`1"
                        | "System.Collections.Generic.IReadOnlyList`1"
                ))
                && args.len() == 1
            {
                leaf(&format!("List<{}>", args[0].api))
            } else if matches!(
                name,
                "System.Collections.Generic.Dictionary`2"
                    | "System.Collections.Generic.IDictionary`2"
                    | "System.Collections.Generic.IReadOnlyDictionary`2"
            ) && args.len() == 2
                && args[0].api == "String"
            {
                leaf(&format!("Map<String, {}>", args[1].api))
            } else {
                return None;
            }
        }
        _ => return None,
    };
    if nullable {
        if result.handle || result.void {
            return None;
        }
        result.api = format!("Option<{}>", result.api);
        result.wire = result.api.clone();
        result.borrowed_string = false;
    }
    Some(result)
}
fn comment(out: &mut String, text: &str) {
    let clean: String = text.chars().filter(|c| !c.is_control() || c.is_whitespace()).collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    writeln!(out, "    /// {clean}").unwrap();
}

pub(super) fn bindings(value: &Json, dotnet: &Path, host: &Path, root: &Path) -> Result<Generated, String> {
    let mut source = String::from(
        "//! Generated NuGet bindings. Do not edit; regenerate from the manifest and lock.\n\nuse csharp\nuse csharp.Session\n\n",
    );
    let mut notes = Vec::new();
    let mut origins = Vec::new();
    let mut shapes = Shapes::new();
    let mut type_names = BTreeSet::new();
    let rows = json_array(value, "types", 512)?;
    for row in rows {
        let preferred = pascal(json_text(row, "name")?);
        let mut name =
            if reserved(&preferred) || !identifier(&preferred) { format!("Nuget{preferred}") } else { preferred };
        if !identifier(&name) {
            notes.push(format!("{}: name unavailable in Carrot", row.get("fullName").as_str().unwrap_or("type")));
            continue;
        }
        if !type_names.insert(name.clone()) {
            name = (2..).map(|i| format!("{name}{i}")).find(|n| type_names.insert(n.clone())).unwrap();
        }
        shapes.insert(key(row, "fullName")?, Shape { name, kind: json_text(row, "kind")?.into() });
    }
    // If an identifier/shape cannot be represented, leave it and all dependent value shapes out rather than guess.
    loop {
        let mut remove = Vec::new();
        for row in rows {
            let k = key(row, "fullName")?;
            let Some(shape) = shapes.get(&k) else { continue };
            if shape.kind == "record"
                && json_array(row, "fields", 128)?.iter().any(|f| {
                    f.get("name").as_str().is_none_or(|n| !carrot_query::package::is_ident(n))
                        || ty(f.get("type"), &shapes, 0).is_none_or(|t| t.handle || t.void)
                })
            {
                remove.push(k);
            } else if shape.kind == "enum"
                && array(row, "variants", 1024)?.iter().any(|n| !carrot_query::package::is_ident(n))
            {
                remove.push(k);
            }
        }
        if remove.is_empty() {
            break;
        }
        for k in remove {
            notes.push(format!("{}: fields or variants unavailable in Carrot", k.1));
            shapes.remove(&k);
        }
    }
    let dotnet = ct_string(portable(dotnet)?);
    let host = ct_string(portable(host)?);
    writeln!(source, "/// Start a private .NET adapter session for this NuGet package.\nfn open_session(timeout: Duration = Duration.from_secs(30)): Result<Session> {{\n    let mut module = csharp.Module.open({dotnet}, {host})?\n    module.set_timeout(timeout)\n    module.open_session()\n}}\n").unwrap();
    let mut methods = BTreeMap::<String, String>::new();
    let mut method_names = BTreeMap::<String, BTreeSet<String>>::new();
    for row in rows {
        let k = key(row, "fullName")?;
        let Some(shape) = shapes.get(&k) else { continue };
        let name = &shape.name;
        match shape.kind.as_str() {
            "record" => {
                writeln!(source, "/// CLR record/value snapshot.\nstruct {name} : Serialize, Deserialize {{").unwrap();
                let mut names = BTreeSet::new();
                for f in json_array(row, "fields", 128)? {
                    let original = json_text(f, "name")?;
                    let preferred = snake(original);
                    let preferred = if identifier(&preferred) { preferred } else { format!("field_{preferred}") };
                    let field = if names.insert(preferred.clone()) {
                        preferred
                    } else {
                        (2..).map(|i| format!("{preferred}_{i}")).find(|n| names.insert(n.clone())).unwrap()
                    };
                    let t = ty(f.get("type"), &shapes, 0).unwrap();
                    if field != original {
                        writeln!(source, "    #[rename({})]", ct_string(original)).unwrap();
                    }
                    writeln!(source, "    {field}: {},", t.api).unwrap();
                }
                source.push_str("}\n\n");
            }
            "enum" => {
                writeln!(
                    source,
                    "/// CLR enum, marshalled by its symbolic variant name.\nenum {name} : Serialize, Deserialize {{"
                )
                .unwrap();
                let mut names = BTreeSet::new();
                for original in array(row, "variants", 1024)? {
                    let preferred = pascal(&original);
                    let variant = if names.insert(preferred.clone()) {
                        preferred
                    } else {
                        (2..).map(|i| format!("{preferred}{i}")).find(|n| names.insert(n.clone())).unwrap()
                    };
                    if variant != original {
                        writeln!(source, "    #[rename({})]", ct_string(&original)).unwrap();
                    }
                    writeln!(source, "    {variant},").unwrap();
                }
                source.push_str("}\n\n");
            }
            "handle" | "interface" => {
                writeln!(source,"/// Managed object identity owned by an exclusive adapter session.\nstruct {name} {{\n    priv id: i64,\n    priv owner: String,\n}}\n").unwrap();
                method_names.entry(name.clone()).or_default().insert("dispose".into());
                let m = methods.entry(name.clone()).or_default();
                m.push_str("    /// Dispose this object and invalidate the handle. Repeated disposal is harmless.\n    fn dispose(&mut self, session: &mut Session): Result<()> {\n        if self.owner != session.identity() { return Result.Err(csharp.InteropError.WrongSession) }\n        if self.id == 0 { return Result.Ok(()) }\n        let id = self.id\n        self.id = 0\n        if session.invoke<ReleaseArgs, bool>(\"release\", &ReleaseArgs { id })? { return Result.Ok(()) }\n        Result.Err(csharp.InteropError.InvalidReply)\n    }\n\n");
            }
            "static" => {
                writeln!(source, "/// Static CLR API namespace.\nstruct {name} {{}}\n").unwrap();
            }
            _ => return Err("invalid managed shape in metadata".into()),
        }
    }
    if shapes.values().any(|s| matches!(s.kind.as_str(), "handle" | "interface")) {
        source.push_str("priv struct ReleaseArgs : Serialize { id: i64 }\n\n");
    }
    for (index, row) in json_array(value, "operations", 3000)?.iter().enumerate() {
        let owner_key = key(row, "owner")?;
        let Some(owner) = shapes.get(&owner_key) else { continue };
        let declared_name = json_text(row, "name")?;
        let kind = json_text(row, "kind")?;
        let instance = kind == "instance";
        if !matches!(kind, "constructor" | "static" | "instance") {
            return Err("invalid managed method kind".into());
        }
        let preferred = if kind == "constructor" { "new".to_owned() } else { snake(declared_name) };
        let Some(result) = ty(row.get("return"), &shapes, 0) else {
            notes.push(format!("{}.{}: unavailable return type", owner.name, declared_name));
            continue;
        };
        let params = json_array(row, "parameters", 20)?;
        let Some(args) = params.iter().map(|p| ty(p.get("type"), &shapes, 0)).collect::<Option<Vec<_>>>() else {
            notes.push(format!("{}.{}: unavailable parameter type", owner.name, declared_name));
            continue;
        };
        if args.iter().any(|t| t.void) || instance && !matches!(owner.kind.as_str(), "handle" | "interface") {
            continue;
        }
        let named = method_names.entry(owner.name.clone()).or_default();
        let preferred = if identifier(&preferred) { preferred } else { format!("call_{preferred}") };
        let name = if identifier(&preferred) && named.insert(preferred.clone()) {
            preferred
        } else {
            (2..)
                .map(|i| format!("{preferred}_{i}"))
                .find(|n| identifier(n) && named.insert(n.clone()))
                .ok_or("cannot name generated overload")?
        };
        let packet = format!("NugetArgs{index}");
        writeln!(source, "priv struct {packet} : Serialize {{").unwrap();
        if instance {
            source.push_str("    receiver: i64,\n");
        }
        for (i, arg) in args.iter().enumerate() {
            writeln!(source, "    arg{i}: {},", arg.wire).unwrap();
        }
        source.push_str("}\n\n");
        let m = methods.entry(owner.name.clone()).or_default();
        comment(m, &format!(".NET API: {}.{}", owner_key.1, declared_name));
        if let Some(summary) = row.get("summary").as_str().filter(|s| !s.trim().is_empty()) {
            comment(m, summary);
        }
        let mut names = BTreeSet::from([
            "session".to_owned(),
            "self".to_owned(),
            "request".to_owned(),
            "id".to_owned(),
            "ok".to_owned(),
        ]);
        let mut parameters = if instance {
            vec!["&self".to_owned(), "session: &mut Session".into()]
        } else {
            vec!["session: &mut Session".to_owned()]
        };
        let mut argument_names = Vec::new();
        for (i, (arg, p)) in args.iter().zip(params).enumerate() {
            let preferred = p.get("name").as_str().map(snake).unwrap_or_else(|| format!("arg{i}"));
            let param = if identifier(&preferred) && names.insert(preferred.clone()) {
                preferred
            } else {
                (0..).map(|n| format!("arg{i}_{n}")).find(|n| names.insert(n.clone())).unwrap()
            };
            let typ = if arg.handle {
                format!("&{}", arg.api)
            } else if arg.borrowed_string {
                "str".into()
            } else {
                arg.api.clone()
            };
            parameters.push(format!("{param}: {typ}"));
            argument_names.push(param);
        }
        writeln!(m, "    fn {name}({}): Result<{}> {{", parameters.join(", "), result.api).unwrap();
        writeln!(m, "        if !session.adapter_is({host}) {{ return Result.Err(csharp.InteropError.WrongSession) }}")
            .unwrap();
        if instance {
            m.push_str("        if self.owner != session.identity() { return Result.Err(csharp.InteropError.WrongSession) }\n        if self.id == 0 { return Result.Err(csharp.InteropError.StaleHandle) }\n");
        }
        let mut fields = if instance { vec!["receiver: self.id".to_owned()] } else { Vec::new() };
        for (i, (arg, param)) in args.iter().zip(&argument_names).enumerate() {
            if arg.handle {
                writeln!(m,"        if {param}.owner != session.identity() {{ return Result.Err(csharp.InteropError.WrongSession) }}\n        if {param}.id == 0 {{ return Result.Err(csharp.InteropError.StaleHandle) }}").unwrap();
                fields.push(format!("arg{i}: {param}.id"));
            } else if arg.borrowed_string {
                fields.push(format!("arg{i}: {param}.to_string()"));
            } else {
                fields.push(format!("arg{i}: {param}"));
            }
        }
        writeln!(m, "        let request = {packet} {{ {} }}", fields.join(", ")).unwrap();
        if result.handle {
            writeln!(m,"        let id = session.invoke<{packet}, i64>(\"op_{index}\", &request)?\n        if id <= 0 {{ return Result.Err(csharp.InteropError.InvalidReply) }}\n        Result.Ok({} {{ id, owner: session.identity().to_string() }})",result.api).unwrap();
        } else if result.void {
            writeln!(m,"        if session.invoke<{packet}, bool>(\"op_{index}\", &request)? {{ return Result.Ok(()) }}\n        Result.Err(csharp.InteropError.InvalidReply)").unwrap();
        } else {
            writeln!(m, "        session.invoke<{packet}, {}>(\"op_{index}\", &request)", result.wire).unwrap();
        }
        m.push_str("    }\n\n");
        if let Some(file) = row.get("docFile").as_str()
            && let Some(line) = row.get("docLine").as_u32().filter(|i| *i > 0)
        {
            if let Ok(path) = checked_path(file, root) {
                origins.push(Origin { item: format!("{}.{}", owner.name, name), path, line, column: 1 });
            }
        }
    }
    for (name, m) in methods {
        writeln!(source, "{name} {{\n{m}}}\n").unwrap();
    }
    if source.contains("#[rename(") {
        let at = source.find("use csharp").unwrap();
        source.insert_str(at, "use std.serialize.rename\n");
    }
    Ok(Generated { source, origins, notes })
}
