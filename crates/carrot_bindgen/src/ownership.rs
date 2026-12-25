//! Opt-in ownership annotations for managed wrapper generation (`spec/bindgen.md`, BG13, issue #1849).
//!
//! Default `carrot bindgen` output stays 100% raw C declarations. When the caller explicitly opts in with
//! `--ownership <manifest.toml>`, this module parses the auditable annotation manifest, validates every named
//! symbol and parameter against the parsed C header [`Module`], and renders safe Carrot wrappers without ever
//! inferring ownership or lifetimes from C naming heuristics.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use crate::model::{Function, Item, Module, Ty};

/// Carrot reserved keywords that generated wrapper identifiers may not use.
const KEYWORDS: &[&str] = &[
    "any",
    "as",
    "break",
    "const",
    "continue",
    "else",
    "enum",
    "error",
    "extern",
    "false",
    "fn",
    "for",
    "if",
    "impl",
    "in",
    "interface",
    "let",
    "loop",
    "match",
    "mut",
    "orelse",
    "own",
    "priv",
    "return",
    "self",
    "Self",
    "struct",
    "true",
    "type",
    "unsafe",
    "use",
    "where",
    "while",
];

/// Parsed opt-in ownership manifest (`schema_version = 1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub schema_version: u32,
    pub handles: Vec<HandleAnnotation>,
    pub views: Vec<ViewAnnotation>,
}

/// An explicit managed-handle annotation (`[[handle]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandleAnnotation {
    pub name: String,
    pub raw_type: String,
    pub factory: String,
    pub deleter: String,
    pub constructor: String,
    pub null_error: Option<String>,
    pub ownership: String,
}

/// An explicit bounded pointer + length view annotation (`[[view]]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewAnnotation {
    pub name: String,
    pub function: String,
    pub ptr_param: usize,
    pub len_param: usize,
    pub max_len: u64,
    pub non_null: bool,
    pub call_wrapper: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Root,
    Handle,
    View,
}

/// Parses an explicit ownership manifest in the deterministic TOML subset (`schema_version = 1`, `[[handle]]`,
/// `[[view]]`). Every unknown key, duplicate key, missing required field, or malformed value is rejected with a
/// line-numbered error.
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut schema_version: Option<u32> = None;
    let mut section = Section::Root;
    let mut current: HashMap<String, (usize, Value)> = HashMap::new();
    let mut section_line = 1usize;
    let mut handles = Vec::new();
    let mut views = Vec::new();

    let flush = |section: Section,
                 section_line: usize,
                 current: &mut HashMap<String, (usize, Value)>,
                 handles: &mut Vec<HandleAnnotation>,
                 views: &mut Vec<ViewAnnotation>|
     -> Result<(), String> {
        match section {
            Section::Root => Ok(()),
            Section::Handle => {
                handles.push(finish_handle(section_line, current)?);
                current.clear();
                Ok(())
            }
            Section::View => {
                views.push(finish_view(section_line, current)?);
                current.clear();
                Ok(())
            }
        }
    };

    for (idx, raw_line) in text.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") {
            flush(section, section_line, &mut current, &mut handles, &mut views)?;
            let header = line[2..line.len() - 2].trim();
            section = match header {
                "handle" => Section::Handle,
                "view" => Section::View,
                other => {
                    return Err(format!(
                        "line {line_no}: unknown ownership annotation table `[[{other}]]` (expected `[[handle]]` or `[[view]]`)"
                    ));
                }
            };
            section_line = line_no;
            continue;
        }
        if line.starts_with('[') {
            return Err(format!("line {line_no}: unsupported table header `{line}` (use `[[handle]]` or `[[view]]`)"));
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            return Err(format!("line {line_no}: expected `key = value`, got `{line}`"));
        };
        let key = raw_key.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!("line {line_no}: invalid key `{key}`"));
        }
        let val = parse_value(raw_val.trim(), line_no)?;
        match section {
            Section::Root => {
                if key != "schema_version" {
                    return Err(format!(
                        "line {line_no}: unknown top-level key `{key}` (only `schema_version` is allowed before `[[handle]]`/`[[view]]`)"
                    ));
                }
                if schema_version.is_some() {
                    return Err(format!("line {line_no}: duplicate `schema_version`"));
                }
                let Value::Int(n) = val else {
                    return Err(format!("line {line_no}: `schema_version` must be an integer"));
                };
                if n != 1 {
                    return Err(format!(
                        "line {line_no}: unsupported ownership manifest `schema_version = {n}` (supported: 1)"
                    ));
                }
                schema_version = Some(1);
            }
            Section::Handle | Section::View => {
                if current.contains_key(key) {
                    return Err(format!("line {line_no}: duplicate key `{key}` in annotation entry"));
                }
                current.insert(key.to_string(), (line_no, val));
            }
        }
    }
    flush(section, section_line, &mut current, &mut handles, &mut views)?;
    let Some(schema_version) = schema_version else {
        return Err("missing required top-level `schema_version = 1`".to_string());
    };
    Ok(Manifest { schema_version, handles, views })
}

#[derive(Clone, Debug)]
enum Value {
    Str(String),
    Int(u64),
    Bool(bool),
}

fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escape = false;
    for (i, ch) in line.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
        } else if ch == '"' {
            in_string = true;
        } else if ch == '#' {
            return &line[..i];
        }
    }
    line
}

fn parse_value(raw: &str, line_no: usize) -> Result<Value, String> {
    if raw.is_empty() {
        return Err(format!("line {line_no}: missing value"));
    }
    if raw == "true" {
        return Ok(Value::Bool(true));
    }
    if raw == "false" {
        return Ok(Value::Bool(false));
    }
    if raw.starts_with('"') {
        if !raw.ends_with('"') || raw.len() < 2 {
            return Err(format!("line {line_no}: unterminated string literal"));
        }
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => return Err(format!("line {line_no}: unsupported escape `\\{other}`")),
                    None => return Err(format!("line {line_no}: trailing backslash in string literal")),
                }
            } else {
                out.push(ch);
            }
        }
        return Ok(Value::Str(out));
    }
    let digits: String = raw.chars().filter(|&c| c != '_').collect();
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let n = digits.parse::<u64>().map_err(|_| format!("line {line_no}: integer out of range: `{raw}`"))?;
        return Ok(Value::Int(n));
    }
    Err(format!("line {line_no}: invalid value `{raw}` (expected string, unsigned integer, or boolean)"))
}

fn take_str(
    map: &mut HashMap<String, (usize, Value)>,
    key: &str,
    context: &str,
    line_no: usize,
) -> Result<String, String> {
    let Some((at, val)) = map.remove(key) else {
        return Err(format!("line {line_no}: {context} is missing required field `{key}`"));
    };
    match val {
        Value::Str(s) if !s.is_empty() => Ok(s),
        Value::Str(_) => Err(format!("line {at}: `{key}` must not be empty")),
        _ => Err(format!("line {at}: `{key}` must be a string")),
    }
}

fn take_opt_str(map: &mut HashMap<String, (usize, Value)>, key: &str) -> Result<Option<String>, String> {
    let Some((at, val)) = map.remove(key) else { return Ok(None) };
    match val {
        Value::Str(s) if !s.is_empty() => Ok(Some(s)),
        Value::Str(_) => Err(format!("line {at}: `{key}` must not be empty")),
        _ => Err(format!("line {at}: `{key}` must be a string")),
    }
}

fn take_u64(
    map: &mut HashMap<String, (usize, Value)>,
    key: &str,
    context: &str,
    line_no: usize,
) -> Result<u64, String> {
    let Some((at, val)) = map.remove(key) else {
        return Err(format!("line {line_no}: {context} is missing required field `{key}`"));
    };
    match val {
        Value::Int(n) => Ok(n),
        _ => Err(format!("line {at}: `{key}` must be a non-negative integer")),
    }
}

fn take_opt_bool(map: &mut HashMap<String, (usize, Value)>, key: &str, default: bool) -> Result<bool, String> {
    let Some((at, val)) = map.remove(key) else { return Ok(default) };
    match val {
        Value::Bool(b) => Ok(b),
        _ => Err(format!("line {at}: `{key}` must be a boolean (`true` or `false`)")),
    }
}

fn reject_unknown_keys(map: &HashMap<String, (usize, Value)>, context: &str) -> Result<(), String> {
    if let Some((key, (at, _))) = map.iter().min_by_key(|(_, (at, _))| *at) {
        return Err(format!("line {at}: unknown field `{key}` in {context}"));
    }
    Ok(())
}

fn finish_handle(line_no: usize, map: &mut HashMap<String, (usize, Value)>) -> Result<HandleAnnotation, String> {
    let name = take_str(map, "name", "[[handle]]", line_no)?;
    let raw_type = take_str(map, "raw_type", &format!("[[handle]] `{name}`"), line_no)?;
    let factory = take_str(map, "factory", &format!("[[handle]] `{name}`"), line_no)?;
    let deleter = take_str(map, "deleter", &format!("[[handle]] `{name}`"), line_no)?;
    let constructor = take_opt_str(map, "constructor")?.unwrap_or_else(|| "new".to_string());
    let null_error = take_opt_str(map, "null_error")?;
    let ownership = take_opt_str(map, "ownership")?.unwrap_or_else(|| "owned".to_string());
    reject_unknown_keys(map, &format!("[[handle]] `{name}`"))?;
    if ownership != "owned" {
        return Err(format!(
            "line {line_no}: [[handle]] `{name}` has unsupported ownership tag `{ownership}` (expected `owned`)"
        ));
    }
    Ok(HandleAnnotation { name, raw_type, factory, deleter, constructor, null_error, ownership })
}

fn finish_view(line_no: usize, map: &mut HashMap<String, (usize, Value)>) -> Result<ViewAnnotation, String> {
    let name = take_str(map, "name", "[[view]]", line_no)?;
    let function = take_str(map, "function", &format!("[[view]] `{name}`"), line_no)?;
    let ptr_param = take_u64(map, "ptr_param", &format!("[[view]] `{name}`"), line_no)? as usize;
    let len_param = take_u64(map, "len_param", &format!("[[view]] `{name}`"), line_no)? as usize;
    let max_len = take_u64(map, "max_len", &format!("[[view]] `{name}`"), line_no)?;
    let non_null = take_opt_bool(map, "non_null", true)?;
    let call_wrapper = take_opt_str(map, "call_wrapper")?;
    reject_unknown_keys(map, &format!("[[view]] `{name}`"))?;
    Ok(ViewAnnotation { name, function, ptr_param, len_param, max_len, non_null, call_wrapper })
}

fn is_valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&name)
}

fn screaming(name: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for ch in name.chars() {
        if ch.is_uppercase() && prev_lower {
            out.push('_');
        }
        prev_lower = ch.is_lowercase() || ch.is_ascii_digit();
        out.extend(ch.to_uppercase());
    }
    out
}

fn escape_carrot_str(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            other => out.push(other),
        }
    }
    out
}

/// Validates `manifest` against `module` and renders the opt-in managed Carrot wrappers.
///
/// Never infers ownership from symbol names: every generated wrapper corresponds 1:1 to a validated entry in
/// `manifest`.
pub fn render_wrappers(module: &Module, manifest: &Manifest, source_label: &str) -> Result<String, String> {
    if manifest.schema_version != 1 {
        return Err(format!("unsupported ownership manifest schema_version {}", manifest.schema_version));
    }
    let aliases: HashMap<&str, &Ty> = module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Alias { name, ty, .. } => Some((name.as_str(), ty)),
            _ => None,
        })
        .collect();
    let records: HashSet<&str> = module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Record(r) => Some(r.name.as_str()),
            _ => None,
        })
        .collect();
    let functions: HashMap<&str, &Function> = module.functions.iter().map(|f| (f.name.as_str(), f)).collect();

    let mut reserved_names: HashSet<String> = HashSet::new();
    for item in &module.items {
        match item {
            Item::Const { name, .. } | Item::Alias { name, .. } => {
                reserved_names.insert(name.clone());
            }
            Item::Record(r) => {
                reserved_names.insert(r.name.clone());
            }
        }
    }
    for f in &module.functions {
        reserved_names.insert(f.name.clone());
    }

    let mut generated_names: HashSet<String> = HashSet::new();
    let mut claimed_factories: HashSet<String> = HashSet::new();
    let mut claimed_views: HashSet<(String, usize, usize)> = HashSet::new();

    struct ValidHandle<'a> {
        spec: &'a HandleAnnotation,
        factory: &'a Function,
        pointee: String,
    }
    struct ValidView<'a> {
        spec: &'a ViewAnnotation,
        function: &'a Function,
        elem_ty: String,
        len_ty: &'static str,
        call_wrapper: String,
    }

    let mut valid_handles = Vec::new();
    for h in &manifest.handles {
        if !is_valid_ident(&h.name) {
            return Err(format!("[[handle]] `{}`: wrapper name is not a valid Carrot identifier", h.name));
        }
        if !is_valid_ident(&h.constructor) {
            return Err(format!(
                "[[handle]] `{}`: constructor `{}` is not a valid Carrot identifier",
                h.name, h.constructor
            ));
        }
        if reserved_names.contains(&h.name) || !generated_names.insert(h.name.clone()) {
            return Err(format!("[[handle]] `{}`: wrapper name conflicts with an existing declaration", h.name));
        }
        if h.raw_type != "CVoid" && !records.contains(h.raw_type.as_str()) && !aliases.contains_key(h.raw_type.as_str())
        {
            return Err(format!(
                "[[handle]] `{}`: unknown `raw_type` `{}` (not declared in `{}`)",
                h.name, h.raw_type, module.header
            ));
        }
        let Some(&factory) = functions.get(h.factory.as_str()) else {
            return Err(format!(
                "[[handle]] `{}`: unknown factory symbol `{}` (not declared in `{}`)",
                h.name, h.factory, module.header
            ));
        };
        if factory.variadic {
            return Err(format!("[[handle]] `{}`: variadic factory `{}` is not supported", h.name, h.factory));
        }
        if !claimed_factories.insert(h.factory.clone()) {
            return Err(format!(
                "[[handle]] `{}`: conflicting annotation for factory `{}` (already annotated)",
                h.name, h.factory
            ));
        }
        let Some(&deleter) = functions.get(h.deleter.as_str()) else {
            return Err(format!(
                "[[handle]] `{}`: unknown deleter symbol `{}` (not declared in `{}`)",
                h.name, h.deleter, module.header
            ));
        };
        if deleter.variadic {
            return Err(format!("[[handle]] `{}`: variadic deleter `{}` is not supported", h.name, h.deleter));
        }
        let factory_ret = resolve_alias(&factory.ret, &aliases);
        let Some(pointee) = pointer_pointee(&factory_ret) else {
            return Err(format!(
                "[[handle]] `{}`: factory `{}` returns `{}`, expected a pointer to `{}`",
                h.name,
                h.factory,
                factory.ret.carrot(),
                h.raw_type
            ));
        };
        let expected_pointee = expected_handle_pointee(&h.raw_type, &aliases);
        if pointee != expected_pointee {
            return Err(format!(
                "[[handle]] `{}`: factory `{}` returns `CPtr<{pointee}>`, which does not match `raw_type = \"{}\"`",
                h.name, h.factory, h.raw_type
            ));
        }
        if deleter.params.len() != 1 {
            return Err(format!(
                "[[handle]] `{}`: deleter `{}` takes {} parameter(s), expected exactly 1 (`CPtr<{pointee}>`)",
                h.name,
                h.deleter,
                deleter.params.len()
            ));
        }
        let deleter_param = resolve_alias(&deleter.params[0].ty, &aliases);
        if pointer_pointee(&deleter_param).as_deref() != Some(pointee.as_str()) {
            return Err(format!(
                "[[handle]] `{}`: deleter `{}` parameter `{}` has type `{}`, expected `CPtr<{pointee}>`",
                h.name,
                h.deleter,
                deleter.params[0].name,
                deleter.params[0].ty.carrot()
            ));
        }
        if deleter.ret != Ty::Void {
            return Err(format!(
                "[[handle]] `{}`: deleter `{}` returns `{}`; deleters must return `void`",
                h.name,
                h.deleter,
                deleter.ret.carrot()
            ));
        }
        valid_handles.push(ValidHandle { spec: h, factory, pointee });
    }

    let mut valid_views = Vec::new();
    for v in &manifest.views {
        if !is_valid_ident(&v.name) {
            return Err(format!("[[view]] `{}`: wrapper name is not a valid Carrot identifier", v.name));
        }
        if reserved_names.contains(&v.name) || !generated_names.insert(v.name.clone()) {
            return Err(format!("[[view]] `{}`: wrapper name conflicts with an existing declaration", v.name));
        }
        let call_wrapper = v.call_wrapper.clone().unwrap_or_else(|| format!("{}_checked", v.function));
        if !is_valid_ident(&call_wrapper) {
            return Err(format!(
                "[[view]] `{}`: `call_wrapper` `{call_wrapper}` is not a valid Carrot identifier",
                v.name
            ));
        }
        if reserved_names.contains(&call_wrapper) || !generated_names.insert(call_wrapper.clone()) {
            return Err(format!(
                "[[view]] `{}`: `call_wrapper` `{call_wrapper}` conflicts with an existing declaration",
                v.name
            ));
        }
        let Some(&func) = functions.get(v.function.as_str()) else {
            return Err(format!(
                "[[view]] `{}`: unknown function symbol `{}` (not declared in `{}`)",
                v.name, v.function, module.header
            ));
        };
        if func.variadic {
            return Err(format!("[[view]] `{}`: variadic function `{}` is not supported", v.name, v.function));
        }
        if v.ptr_param >= func.params.len() {
            return Err(format!(
                "[[view]] `{}`: `ptr_param = {}` is out of range for `{}` (which has {} parameter(s))",
                v.name,
                v.ptr_param,
                v.function,
                func.params.len()
            ));
        }
        if v.len_param >= func.params.len() {
            return Err(format!(
                "[[view]] `{}`: `len_param = {}` is out of range for `{}` (which has {} parameter(s))",
                v.name,
                v.len_param,
                v.function,
                func.params.len()
            ));
        }
        if v.ptr_param == v.len_param {
            return Err(format!(
                "[[view]] `{}`: `ptr_param` and `len_param` must refer to distinct parameters (both are {})",
                v.name, v.ptr_param
            ));
        }
        if !claimed_views.insert((v.function.clone(), v.ptr_param, v.len_param)) {
            return Err(format!(
                "[[view]] `{}`: conflicting annotation for `{}` parameters ({}, {})",
                v.name, v.function, v.ptr_param, v.len_param
            ));
        }
        if v.max_len == 0 {
            return Err(format!("[[view]] `{}`: `max_len` must be greater than 0", v.name));
        }
        let ptr_ty = resolve_alias(&func.params[v.ptr_param].ty, &aliases);
        let Some(elem_ty) = pointer_pointee(&ptr_ty) else {
            return Err(format!(
                "[[view]] `{}`: parameter {} (`{}`) of `{}` has type `{}`, expected a pointer",
                v.name,
                v.ptr_param,
                func.params[v.ptr_param].name,
                v.function,
                func.params[v.ptr_param].ty.carrot()
            ));
        };
        if elem_ty == "CVoid" {
            return Err(format!(
                "[[view]] `{}`: parameter {} (`{}`) of `{}` is `CPtr<CVoid>`; bounded views require a typed element pointer",
                v.name, v.ptr_param, func.params[v.ptr_param].name, v.function
            ));
        }
        let len_resolved = resolve_alias(&func.params[v.len_param].ty, &aliases);
        let Some((len_ty, max_representable)) = int_len_type(&len_resolved) else {
            return Err(format!(
                "[[view]] `{}`: parameter {} (`{}`) of `{}` has type `{}`, expected an integer length type",
                v.name,
                v.len_param,
                func.params[v.len_param].name,
                v.function,
                func.params[v.len_param].ty.carrot()
            ));
        };
        if v.max_len > max_representable {
            return Err(format!(
                "[[view]] `{}`: `max_len = {}` exceeds the positive range of `{len_ty}` (max {max_representable})",
                v.name, v.max_len
            ));
        }
        valid_views.push(ValidView { spec: v, function: func, elem_ty, len_ty, call_wrapper });
    }

    if valid_handles.is_empty() && valid_views.is_empty() {
        return Ok(String::new());
    }

    let mut out = String::new();
    let _ = writeln!(out, "\n// Managed wrappers generated from explicit ownership annotations `{source_label}`.");
    let _ = writeln!(
        out,
        "// Every wrapper below is driven solely by the manifest; no ownership is inferred from C names.\n"
    );
    out.push_str(
        "enum BindgenOwnershipError: Eq, Debug {\n\
         \x20   NullHandle(String),\n\
         \x20   NullPointer,\n\
         \x20   LengthExceedsBound { len: usize, max_len: usize },\n\
         }\n",
    );

    for handle in &valid_handles {
        let h = handle.spec;
        let ptr_ty = format!("CPtr<{}>", handle.pointee);
        let null_msg = escape_carrot_str(h.null_error.as_deref().unwrap_or(&format!("{} returned null", h.factory)));
        let params: Vec<String> =
            handle.factory.params.iter().map(|p| format!("{}: {}", p.name, p.ty.carrot())).collect();
        let args: Vec<String> = handle.factory.params.iter().map(|p| p.name.clone()).collect();
        let _ = writeln!(out, "\n/// Explicit managed handle for `{}` (ownership: `{}`).", h.raw_type, h.ownership);
        let _ = writeln!(out, "/// Created by `{}` and released at most once by `{}`.", h.factory, h.deleter);
        let _ = writeln!(out, "struct {} {{\n    priv raw: {ptr_ty},\n}}\n", h.name);
        let _ = writeln!(out, "{} {{", h.name);
        let _ = writeln!(
            out,
            "    fn {}({}): Result<{}, BindgenOwnershipError> {{\n\
             \x20       let ptr = unsafe {{ {}({}) }}\n\
             \x20       if unsafe {{ ptr.is_null() }} {{\n\
             \x20           return Result.Err(BindgenOwnershipError.NullHandle(String.from(\"{null_msg}\")))\n\
             \x20       }}\n\
             \x20       Result.Ok({} {{ raw: ptr }})\n\
             \x20   }}\n",
            h.constructor,
            params.join(", "),
            h.name,
            h.factory,
            args.join(", "),
            h.name,
        );
        let _ = writeln!(
            out,
            "    fn is_open(&self): bool {{\n\
             \x20       unsafe {{ !self.raw.is_null() }}\n\
             \x20   }}\n"
        );
        let _ = writeln!(
            out,
            "    fn close(&mut self) {{\n\
             \x20       if unsafe {{ !self.raw.is_null() }} {{\n\
             \x20           let ptr = self.raw\n\
             \x20           self.raw = unsafe {{ {ptr_ty}.null() }}\n\
             \x20           unsafe {{ {}(ptr) }}\n\
             \x20       }}\n\
             \x20   }}\n",
            h.deleter
        );
        let _ = writeln!(
            out,
            "    unsafe fn as_raw(&self): {ptr_ty} {{\n\
             \x20       self.raw\n\
             \x20   }}\n"
        );
        let _ = writeln!(
            out,
            "    unsafe fn into_raw(self): {ptr_ty} {{\n\
             \x20       let mut this = self\n\
             \x20       let ptr = this.raw\n\
             \x20       this.raw = unsafe {{ {ptr_ty}.null() }}\n\
             \x20       ptr\n\
             \x20   }}\n\
             }}\n"
        );
        let _ = writeln!(
            out,
            "{} : Drop {{\n\
             \x20   fn drop(&mut self) {{\n\
             \x20       self.close()\n\
             \x20   }}\n\
             }}",
            h.name
        );
    }

    for view in &valid_views {
        let v = view.spec;
        let ptr_ty = format!("CPtr<{}>", view.elem_ty);
        let max_const = format!("{}_MAX_LEN", screaming(&v.name));
        let _ = writeln!(
            out,
            "\n/// Explicit bounded pointer + length view for `{}` (ptr_param={}, len_param={}, max_len={}, non_null={}).",
            v.function, v.ptr_param, v.len_param, v.max_len, v.non_null
        );
        let _ = writeln!(out, "const {max_const}: usize = {}", v.max_len);
        let _ = writeln!(out, "struct {} {{\n    priv ptr: {ptr_ty},\n    priv len: usize,\n}}\n", v.name);
        let _ = writeln!(out, "{} {{", v.name);
        let _ = writeln!(
            out,
            "    fn from_raw(ptr: {ptr_ty}, len: usize): Result<{}, BindgenOwnershipError> {{\n\
             \x20       if len > {max_const} {{\n\
             \x20           return Result.Err(BindgenOwnershipError.LengthExceedsBound {{ len, max_len: {max_const} }})\n\
             \x20       }}",
            v.name
        );
        if v.non_null {
            out.push_str(
                "        if len > 0 && unsafe { ptr.is_null() } {\n\
                 \x20           return Result.Err(BindgenOwnershipError.NullPointer)\n\
                 \x20       }\n",
            );
        }
        let _ = writeln!(
            out,
            "        Result.Ok({} {{ ptr, len }})\n\
             \x20   }}\n",
            v.name
        );
        let _ = writeln!(
            out,
            "    fn len(&self): usize {{\n\
             \x20       self.len\n\
             \x20   }}\n"
        );
        let _ = writeln!(
            out,
            "    fn is_empty(&self): bool {{\n\
             \x20       self.len == 0\n\
             \x20   }}\n"
        );
        let _ = writeln!(
            out,
            "    fn as_slice(&self): [{}] {{\n\
             \x20       unsafe {{ __slice_raw(self.ptr, self.len) }}\n\
             \x20   }}\n\
             }}\n",
            view.elem_ty
        );

        let mut wrapper_params = vec![format!("view: &{}", v.name)];
        let mut call_args = Vec::new();
        for (idx, param) in view.function.params.iter().enumerate() {
            if idx == v.ptr_param {
                call_args.push("view.ptr".to_string());
            } else if idx == v.len_param {
                if view.len_ty == "usize" {
                    call_args.push("view.len".to_string());
                } else {
                    call_args.push(format!("view.len as {}", view.len_ty));
                }
            } else {
                let p_name = if param.name == "view" { "view_arg".to_string() } else { param.name.clone() };
                wrapper_params.push(format!("{p_name}: {}", param.ty.carrot()));
                call_args.push(p_name);
            }
        }
        let ret_sig =
            if view.function.ret == Ty::Void { String::new() } else { format!(": {}", view.function.ret.carrot()) };
        let _ = writeln!(
            out,
            "fn {}({}){ret_sig} {{\n\
             \x20   unsafe {{ {}({}) }}\n\
             }}",
            view.call_wrapper,
            wrapper_params.join(", "),
            v.function,
            call_args.join(", "),
        );
    }

    Ok(out)
}

fn resolve_alias(ty: &Ty, aliases: &HashMap<&str, &Ty>) -> Ty {
    let mut current = ty.clone();
    let mut seen = HashSet::new();
    while let Ty::Named(name) = &current {
        if !seen.insert(name.clone()) {
            break;
        }
        if let Some(target) = aliases.get(name.as_str()) {
            current = (*target).clone();
        } else {
            break;
        }
    }
    current
}

fn expected_handle_pointee(raw_type: &str, aliases: &HashMap<&str, &Ty>) -> String {
    let resolved = resolve_alias(&Ty::Named(raw_type.to_string()), aliases);
    if let Some(inner) = pointer_pointee(&resolved) {
        return inner;
    }
    resolved.carrot()
}

fn pointer_pointee(ty: &Ty) -> Option<String> {
    match ty {
        Ty::Ptr(inner) => Some(inner.carrot()),
        _ => None,
    }
}

fn int_len_type(ty: &Ty) -> Option<(&'static str, u64)> {
    match ty {
        Ty::Prim("usize") => Some(("usize", u64::MAX)),
        Ty::Prim("u8") => Some(("u8", u8::MAX as u64)),
        Ty::Prim("u16") => Some(("u16", u16::MAX as u64)),
        Ty::Prim("u32") => Some(("u32", u32::MAX as u64)),
        Ty::Prim("u64") => Some(("u64", u64::MAX)),
        Ty::Prim("isize") => Some(("isize", i64::MAX as u64)),
        Ty::Prim("i8") => Some(("i8", i8::MAX as u64)),
        Ty::Prim("i16") => Some(("i16", i16::MAX as u64)),
        Ty::Prim("i32") => Some(("i32", i32::MAX as u64)),
        Ty::Prim("i64") => Some(("i64", i64::MAX as u64)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Layout, Param, Record};

    fn sample_module() -> Module {
        Module {
            header: "widget.h".into(),
            items: vec![Item::Record(Record {
                name: "Widget".into(),
                is_union: false,
                is_copy: false,
                note: None,
                fields: Vec::new(),
                members: Vec::new(),
                size: 0,
                align: 1,
                layout: Layout::Opaque { reason: None },
            })],
            functions: vec![
                Function {
                    name: "widget_create".into(),
                    ret: Ty::Ptr(Box::new(Ty::Named("Widget".into()))),
                    params: vec![Param { name: "seed".into(), ty: Ty::Prim("i32") }],
                    variadic: false,
                    wrapper_of: None,
                },
                Function {
                    name: "widget_destroy".into(),
                    ret: Ty::Void,
                    params: vec![Param { name: "w".into(), ty: Ty::Ptr(Box::new(Ty::Named("Widget".into()))) }],
                    variadic: false,
                    wrapper_of: None,
                },
                Function {
                    name: "sum_bytes".into(),
                    ret: Ty::Prim("u64"),
                    params: vec![
                        Param { name: "data".into(), ty: Ty::Ptr(Box::new(Ty::Prim("u8"))) },
                        Param { name: "len".into(), ty: Ty::Prim("usize") },
                    ],
                    variadic: false,
                    wrapper_of: None,
                },
            ],
            notes: Vec::new(),
        }
    }

    #[test]
    fn valid_manifest_renders_handle_and_bounded_view_wrappers() {
        let text = r#"
schema_version = 1

[[handle]]
name = "ManagedWidget"
raw_type = "Widget"
factory = "widget_create"
deleter = "widget_destroy"
null_error = "widget_create failed"
ownership = "owned"

[[view]]
name = "ByteSpan"
function = "sum_bytes"
ptr_param = 0
len_param = 1
max_len = 256
non_null = true
"#;
        let manifest = parse_manifest(text).unwrap();
        let rendered = render_wrappers(&sample_module(), &manifest, "widget.ownership.toml").unwrap();
        assert!(rendered.contains("enum BindgenOwnershipError: Eq, Debug"), "{rendered}");
        assert!(rendered.contains("struct ManagedWidget {\n    priv raw: CPtr<Widget>,\n}"), "{rendered}");
        assert!(rendered.contains("fn new(seed: i32): Result<ManagedWidget, BindgenOwnershipError>"), "{rendered}");
        assert!(rendered.contains("String.from(\"widget_create failed\")"), "{rendered}");
        assert!(
            rendered.contains("self.raw = unsafe { CPtr<Widget>.null() }\n            unsafe { widget_destroy(ptr) }"),
            "{rendered}"
        );
        assert!(
            rendered.contains("ManagedWidget : Drop {\n    fn drop(&mut self) {\n        self.close()\n    }\n}"),
            "{rendered}"
        );
        assert!(rendered.contains("const BYTE_SPAN_MAX_LEN: usize = 256"), "{rendered}");
        assert!(
            rendered.contains("fn from_raw(ptr: CPtr<u8>, len: usize): Result<ByteSpan, BindgenOwnershipError>"),
            "{rendered}"
        );
        assert!(rendered.contains("if len > 0 && unsafe { ptr.is_null() }"), "{rendered}");
        assert!(
            rendered.contains("fn as_slice(&self): [u8] {\n        unsafe { __slice_raw(self.ptr, self.len) }\n    }"),
            "{rendered}"
        );
        assert!(
            rendered.contains(
                "fn sum_bytes_checked(view: &ByteSpan): u64 {\n    unsafe { sum_bytes(view.ptr, view.len) }\n}"
            ),
            "{rendered}"
        );
    }

    #[test]
    fn rejects_unknown_symbol_missing_deleter_and_malformed_annotations() {
        // Missing deleter
        let err = parse_manifest(
            "schema_version = 1\n[[handle]]\nname = \"H\"\nraw_type = \"Widget\"\nfactory = \"widget_create\"\n",
        )
        .unwrap_err();
        assert!(err.contains("deleter"), "{err}");

        // Malformed schema version
        let err = parse_manifest("schema_version = 2\n").unwrap_err();
        assert!(err.contains("schema_version = 2"), "{err}");

        // Malformed line
        let err = parse_manifest("schema_version = 1\nnot_a_pair\n").unwrap_err();
        assert!(err.contains("key = value"), "{err}");

        // Unknown symbol in module
        let m = parse_manifest(
            "schema_version = 1\n[[handle]]\nname = \"H\"\nraw_type = \"Widget\"\nfactory = \"missing_fn\"\ndeleter = \"widget_destroy\"\n",
        )
        .unwrap();
        let err = render_wrappers(&sample_module(), &m, "bad.toml").unwrap_err();
        assert!(err.contains("unknown factory symbol `missing_fn`"), "{err}");

        // Invalid parameter index
        let m = parse_manifest(
            "schema_version = 1\n[[view]]\nname = \"V\"\nfunction = \"sum_bytes\"\nptr_param = 0\nlen_param = 9\nmax_len = 8\n",
        )
        .unwrap();
        let err = render_wrappers(&sample_module(), &m, "bad.toml").unwrap_err();
        assert!(err.contains("out of range"), "{err}");

        // Conflicting duplicate factory annotation
        let m = parse_manifest(
            "schema_version = 1\n\
             [[handle]]\nname = \"H1\"\nraw_type = \"Widget\"\nfactory = \"widget_create\"\ndeleter = \"widget_destroy\"\n\
             [[handle]]\nname = \"H2\"\nraw_type = \"Widget\"\nfactory = \"widget_create\"\ndeleter = \"widget_destroy\"\n",
        )
        .unwrap();
        let err = render_wrappers(&sample_module(), &m, "conflict.toml").unwrap_err();
        assert!(err.contains("conflicting annotation"), "{err}");
    }
}
