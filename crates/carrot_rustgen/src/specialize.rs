//! An explicit, finite request for a Rust monomorphization. The manifest is
//! data: arbitrary Rust expressions and source fragments are not accepted.

use crate::api::is_carrot_ident;
use crate::rustdoc::{GenericParam, Kind, Krate, Ty};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Instantiation {
    pub(crate) alias: String,
    pub(crate) item: String,
    pub(crate) args: Vec<Argument>,
    pub(crate) methods: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub(crate) enum Argument {
    Type(String),
    Const(u64),
}

impl Instantiation {
    /// Parse `export_name = module::function::<i32, 4>`.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 1024 {
            return Err("Rust instantiation exceeds 1024 bytes".into());
        }
        let (alias, call) = text.split_once('=').ok_or("expected an alias and a concrete Rust instantiation")?;
        let alias = alias.trim();
        let (alias, call, methods) = if let Some(alias) = alias.strip_prefix("type ") {
            let (call, methods) =
                call.split_once('{').ok_or("expected `{ method, ... }` after the generic Rust type")?;
            let methods = methods.trim().strip_suffix('}').ok_or("unterminated Rust method list")?;
            let methods: Vec<_> = if methods.trim().is_empty() {
                Vec::new()
            } else {
                methods.split(',').map(str::trim).map(str::to_string).collect()
            };
            if methods.len() > 32 || methods.iter().any(|m| !rust_ident(m)) {
                return Err("invalid or oversized explicit Rust method list".into());
            }
            (alias.trim(), call, Some(methods))
        } else {
            (alias, call, None)
        };
        let (item, args) = call.trim().split_once("::<").ok_or("expected explicit Rust arguments in `::<...>`")?;
        let item = item.trim();
        let args = args.strip_suffix('>').ok_or("unterminated Rust instantiation arguments")?;
        if !is_carrot_ident(alias) || alias.len() > 96 || !item.split("::").all(rust_ident) {
            return Err("invalid export alias or Rust item path in instantiation".into());
        }
        let args = args.split(',').map(str::trim).map(argument).collect::<Result<Vec<_>, _>>()?;
        if args.is_empty() || args.len() > 16 {
            return Err("a Rust instantiation needs between one and sixteen explicit arguments".into());
        }
        Ok(Self { alias: alias.into(), item: item.into(), args, methods })
    }
}

pub(crate) fn rust_ident(text: &str) -> bool {
    text.as_bytes().first().is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && text != "_"
}

fn argument(text: &str) -> Result<Argument, String> {
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse::<u64>().map(Argument::Const).map_err(|_| "oversized Rust const argument".into());
    }
    if text == "()" || text.split("::").all(rust_ident) || fixed_array(text).is_some() {
        return Ok(Argument::Type(text.into()));
    }
    Err(format!(
        "invalid Rust argument `{text}`: use a named type, `()`, a fixed array `[Type; N]`, or a decimal integer"
    ))
}

/// Parse only a bounded literal array type. Deliberately excludes const expressions, references,
/// nested type expressions and arbitrary Rust source.
pub(crate) fn fixed_array(text: &str) -> Option<(&str, u64)> {
    let (inner, len) = text.strip_prefix('[')?.strip_suffix(']')?.split_once(';')?;
    let inner = inner.trim();
    let len = len.trim();
    if !inner.split("::").all(rust_ident) || len.is_empty() || !len.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let len = len.parse::<u64>().ok()?;
    (len <= 1_048_576).then_some((inner, len))
}

pub(crate) enum Value {
    Type(Ty, String),
    Const(u64),
}

impl Value {
    pub fn rust(&self) -> String {
        match self {
            Self::Type(_, rust) => rust.clone(),
            Self::Const(n) => n.to_string(),
        }
    }
}

pub(crate) struct Substitution {
    pub actual: Vec<Value>,
    names: BTreeMap<String, usize>,
    projections: BTreeMap<String, Ty>,
}

impl Substitution {
    pub fn new(
        params: &[GenericParam],
        args: &[Argument],
        resolve_type: impl Fn(&str) -> Result<(Ty, String), String>,
    ) -> Result<Self, String> {
        if params.len() != args.len() {
            return Err(format!("expected {} explicit Rust arguments, got {}", params.len(), args.len()));
        }
        let mut names = BTreeMap::new();
        let mut actual = Vec::new();
        for (param, arg) in params.iter().zip(args) {
            let (name, value) = match (param, arg) {
                (GenericParam::Type(name), Argument::Type(ty)) => {
                    let (ty, rust) = resolve_type(ty)?;
                    (name, Value::Type(ty, rust))
                }
                (GenericParam::Const(name), Argument::Const(n)) => (name, Value::Const(*n)),
                (GenericParam::Type(name), _) => return Err(format!("Rust parameter `{name}` needs a type argument")),
                (GenericParam::Const(name), _) => {
                    return Err(format!("Rust parameter `{name}` needs a const argument"));
                }
            };
            names.insert(name.clone(), actual.len());
            actual.push(value);
        }
        Ok(Self { actual, names, projections: BTreeMap::new() })
    }

    pub fn match_impl(pattern: &[Ty], actual: &[Ty]) -> Option<Self> {
        if pattern.len() != actual.len() {
            return None;
        }
        let mut names = BTreeMap::new();
        let mut values: Vec<Value> = Vec::new();
        for (pattern, actual) in pattern.iter().zip(actual) {
            if !Self::match_type(pattern, actual, &mut names, &mut values) {
                return None;
            }
        }
        Some(Self { actual: values, names, projections: BTreeMap::new() })
    }

    fn match_type(pattern: &Ty, actual: &Ty, names: &mut BTreeMap<String, usize>, values: &mut Vec<Value>) -> bool {
        match (pattern, actual) {
            (Ty::Generic(name), actual) => {
                if let Some(index) = names.get(name) {
                    matches!(&values[*index], Value::Type(previous, _) if same_type(previous, actual))
                } else {
                    names.insert(name.clone(), values.len());
                    values.push(Value::Type(actual.clone(), String::new()));
                    true
                }
            }
            (Ty::Array(p, plen), Ty::Array(a, alen)) if plen == alen => Self::match_type(p, a, names, values),
            (Ty::Path { id: Some(pi), args: p, .. }, Ty::Path { id: Some(ai), args: a, .. })
                if pi == ai && p.len() == a.len() =>
            {
                p.iter().zip(a).all(|(p, a)| Self::match_type(p, a, names, values))
            }
            (pattern, actual) => same_type(pattern, actual),
        }
    }

    /// Resolve associated types on explicitly supplied generic arguments from a single applicable
    /// unconditional trait impl. A projection is tied to the exact trait identity, never a method/trait
    /// name. Conditional, synthetic, negative, blanket and ambiguous implementations remain unknown.
    /// The generated Rust call is still checked by rustc (including the selected impl's bounds).
    pub fn resolve_associated(&mut self, krate: &Krate) {
        let mut projections = BTreeMap::new();
        for (name, index) in &self.names {
            let Value::Type(actual, _) = &self.actual[*index] else { continue };
            for item in krate.items.values() {
                let Kind::Impl(block) = &item.kind else { continue };
                let Some(trait_id) = block.trait_id else { continue };
                if !block.positive_concrete || !block.unconditional {
                    continue;
                }
                let Some(matched) = Self::match_impl(std::slice::from_ref(&block.target), std::slice::from_ref(actual))
                else {
                    continue;
                };
                for projected in block.items.iter().filter_map(|id| krate.item(*id)) {
                    let Kind::Associated(Some(result)) = &projected.kind else { continue };
                    let Some(associated) = &projected.name else { continue };
                    let key = format!("<{name} as #{trait_id}>::{associated}");
                    let result = matched.apply(result);
                    // Refuse ambiguous candidates, even if they happen to have matching spelling.
                    projections.entry(key).and_modify(|previous| *previous = None).or_insert(Some(result));
                }
            }
        }
        for (key, ty) in projections {
            if let Some(ty) = ty {
                self.projections.insert(key, ty);
            }
        }
    }

    pub fn apply(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Generic(name) => match self.names.get(name).and_then(|i| self.actual.get(*i)) {
                Some(Value::Type(ty, _)) => ty.clone(),
                _ => self.projections.get(name).cloned().unwrap_or_else(|| ty.clone()),
            },
            Ty::Path { path, id, args } => {
                Ty::Path { path: path.clone(), id: *id, args: args.iter().map(|arg| self.apply(arg)).collect() }
            }
            Ty::Ref { mutable, inner } => Ty::Ref { mutable: *mutable, inner: Box::new(self.apply(inner)) },
            Ty::Ptr { mutable, inner } => Ty::Ptr { mutable: *mutable, inner: Box::new(self.apply(inner)) },
            Ty::Slice(inner) => Ty::Slice(Box::new(self.apply(inner))),
            Ty::Array(inner, len) => {
                let concrete = match self.names.get(len).and_then(|i| self.actual.get(*i)) {
                    Some(Value::Const(n)) => n.to_string(),
                    _ => len.clone(),
                };
                Ty::Array(Box::new(self.apply(inner)), concrete)
            }
            Ty::Tuple(items) => Ty::Tuple(items.iter().map(|item| self.apply(item)).collect()),
            _ => ty.clone(),
        }
    }
}

/// Rustdoc path spellings can differ through reexports; if an id is
/// present compare identity and its recursively resolved arguments.
pub(crate) fn same_type(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Path { id: Some(a), args: left, .. }, Ty::Path { id: Some(b), args: right, .. }) => {
            a == b && left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same_type(a, b))
        }
        (Ty::Path { path: a, id: None, args: left }, Ty::Path { path: b, id: None, args: right }) => {
            a == b && left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same_type(a, b))
        }
        _ => a == b,
    }
}

/// Requests a nonblocking, explicitly-polled binding for a public async Rust function.
#[derive(Clone, Debug)]
pub struct AsyncBinding {
    pub(crate) alias: String,
    pub(crate) item: String,
    pub(crate) args: Vec<Argument>,
}

impl AsyncBinding {
    /// Parse `export_name = module::work`, optionally with explicit `::<...>` arguments.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.contains("::<") {
            let spec = Instantiation::parse(text)?;
            if spec.methods.is_some() {
                return Err("an async request needs a public free function, not a Rust type".into());
            }
            return Ok(Self { alias: spec.alias, item: spec.item, args: spec.args });
        }
        let (alias, item) = text.split_once('=').ok_or("expected an alias and a public async Rust function")?;
        let (alias, item) = (alias.trim(), item.trim());
        if !is_carrot_ident(alias) || alias.len() > 96 || text.len() > 1024 || !item.split("::").all(rust_ident) {
            return Err("invalid export alias or Rust async function path".into());
        }
        Ok(Self { alias: alias.into(), item: item.into(), args: Vec::new() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_structured_request_can_reach_generated_rust() {
        let request = Instantiation::parse("fill_i32 = tools::fill::<i32, 4>").unwrap();
        assert_eq!(request.alias, "fill_i32");
        assert_eq!(request.item, "tools::fill");
        assert_eq!(request.args.len(), 2);
        assert!(Instantiation::parse("type Bytes = Buffer::<[u8; 8]> { new, push }").is_ok());
        for bad in [
            "f = foo",
            "x = foo::<{ side_effect() }>",
            "x = foo::<line!()>",
            "x = foo::<i32>; mod ex",
            "x = foo::<Vec<i32>>",
            "x = foo::<[u8; 1 + 1]>",
            "x = foo::<[u8; { evil() }]>",
            "x = foo::<[u8; 1000000000]>",
            "x = foo::<[&u8; 8]>",
            "unsafe = foo::<i32>",
            "f = crate::bad-arg::<i32>",
            "f = foo::<>",
            "f = foo::<i32,,u8>",
        ] {
            assert!(Instantiation::parse(bad).is_err(), "{bad}");
        }
    }
}
