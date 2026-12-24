//! The part of rustdoc's JSON output this tool reads (`spec/rust-interop.md`, RI2).
//!
//! rustdoc's JSON format is unstable: it carries a `format_version` that changes with the toolchain, and an item's
//! shape changes with it. This module reads **one** version ([`SUPPORTED_FORMAT`]) and refuses every other, so a
//! toolchain bump is a deliberate edit of this file together with the golden outputs, never a silent
//! misreading. It keeps only what the generator needs: modules and re-exports, structs, enums, functions, constants,
//! and inherent impls, with the types of their signatures.

use carrot_json::json::Json;
use std::collections::HashMap;

/// The rustdoc JSON `format_version` this tool reads (the one Rust 1.100 writes).
pub const SUPPORTED_FORMAT: u32 = 61;

/// A crate's public API as rustdoc described it.
pub struct Krate {
    /// The crate's name: the root module's name, as Rust code names it.
    pub name: String,
    pub version: Option<String>,
    pub format_version: u32,
    /// The target triple the JSON was produced for (`x86_64-unknown-linux-gnu`).
    pub triple: String,
    pub root: u32,
    pub items: HashMap<u32, Item>,
    /// Trait paths from the external item index. Used only for verified public reexports or known core paths.
    pub external_traits: HashMap<u32, String>,
    /// Only actual standard-library declarations qualify for the special checked value conversions.
    pub standard_types: HashMap<u32, String>,
}

pub struct Item {
    pub id: u32,
    pub name: Option<String>,
    pub public: bool,
    pub attrs: Attrs,
    pub docs: Option<String>,
    /// The file and line of the item's span, as rustdoc wrote them (relative to the crate).
    pub file: Option<String>,
    pub line: u32,
    pub column: u32,
    pub kind: Kind,
}

/// A declaration span in the Rust source used by the documentation build.
#[derive(Clone)]
pub struct SourceLocation {
    pub file: String,
    pub line: u32,
    pub column: u32,
}

impl Item {
    pub fn location(&self) -> Option<SourceLocation> {
        (self.line > 0 && self.column > 0).then_some(())?;
        Some(SourceLocation { file: self.file.clone()?, line: self.line, column: self.column })
    }
}

/// The attributes the generator cares about.
#[derive(Default, Clone)]
pub struct Attrs {
    pub repr_c: bool,
    pub non_exhaustive: bool,
    /// `repr(u8)`, `repr(i32)`, ...
    pub repr_int: Option<String>,
    /// `repr(packed)`, `repr(align(N))`, or `repr(transparent)`: a layout this tool does not reproduce.
    pub repr_other: bool,
    /// `#[no_mangle]` or `#[export_name = "..."]`, and the exported name in the second case.
    pub no_mangle: bool,
    pub export_name: Option<String>,
}

pub enum StructKind {
    Unit,
    Tuple,
    /// Named fields. `stripped` is true when the struct has a private field.
    Plain {
        fields: Vec<u32>,
        stripped: bool,
    },
}

pub enum Kind {
    Module(Vec<u32>),
    Struct {
        kind: StructKind,
        generic: bool,
        impls: Vec<u32>,
        params: Vec<GenericParam>,
        borrowed: bool,
    },
    Enum {
        variants: Vec<u32>,
        stripped: bool,
        generic: bool,
        impls: Vec<u32>,
        params: Vec<GenericParam>,
        borrowed: bool,
    },
    Variant {
        plain: bool,
        /// Public constructor fields, in source order. None for a stripped field.
        fields: Option<Vec<u32>>,
        named: bool,
        discriminant: Option<String>,
    },
    Field(Ty),
    Associated(Option<Ty>),
    Function(Func),
    Constant {
        ty: Ty,
        expr: String,
        literal: bool,
    },
    Use {
        target: Option<u32>,
        name: String,
        glob: bool,
    },
    Impl(ImplDef),
    Trait {
        items: Vec<u32>,
    },
    /// A named, concrete alias to a sized standard collection, e.g. `type ColorScheme = BTreeMap<String, Color>`.
    OwnedCollectionAlias,
    /// Transparent, lifetime-free alias; its target is resolved with the supplied type arguments.
    TypeAlias {
        target: Ty,
        params: Vec<GenericParam>,
        owned: bool,
    },
    Other(String),
}

#[derive(Clone, Default)]
pub struct Func {
    /// `(name, type)`; the receiver of a method is the first entry, named `self`.
    pub inputs: Vec<(String, Ty)>,
    pub output: Option<Ty>,
    pub variadic: bool,
    /// A shared result proved to live for the entire process (not an elided receiver borrow).
    pub static_result: bool,
    /// A type or const parameter (or an `impl Trait` argument): the function has no single C signature.
    pub generic: bool,
    pub params: Vec<GenericParam>,
    /// Candidates for a finite input specialization. The builder verifies the actual
    /// standard-library trait ID before choosing a concrete borrowed input or integer range.
    pub known_input_bounds: Vec<(String, u32, Ty)>,
    pub is_async: bool,
    pub is_unsafe: bool,
    /// `extern "C"`.
    pub abi_c: bool,
}

/// Rust's lifetime parameters never get ABI arguments; type and const
/// parameters must be instantiated explicitly in declaration order.
#[derive(Clone, Debug)]
pub enum GenericParam {
    Type(String),
    Const(String),
}

pub fn generic_params(generics: &Json) -> Vec<GenericParam> {
    generics
        .get("params")
        .as_array()
        .iter()
        .filter_map(|param| {
            let name = param.get("name").as_str()?.to_string();
            let kind = param.get("kind");
            if !kind.get("type").is_null() {
                Some(GenericParam::Type(name))
            } else if !kind.get("const").is_null() {
                Some(GenericParam::Const(name))
            } else {
                None
            }
        })
        .collect()
}

pub struct ImplDef {
    /// An `impl Type { ... }` block: no trait, not synthetic, not a blanket impl.
    pub inherent: bool,
    pub trait_id: Option<u32>,
    pub trait_name: Option<String>,
    pub positive_concrete: bool,
    /// A rustdoc instance of the unconditionally reflexive `impl<T> From<T> for T`.
    pub reflexive_from_blanket: bool,
    pub provided: Vec<String>,
    pub associated: bool,
    /// No where predicates or bounds on the type parameters (for inferred concrete methods).
    pub unconditional: bool,
    pub generic: bool,
    /// `impl Drop for Type`.
    pub drop_trait: bool,
    /// The type the block is for, when it is a local path.
    pub for_id: Option<u32>,
    pub target: Ty,
    pub items: Vec<u32>,
}

/// A type as it appears in a signature or a field.
#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Prim(String),
    Generic(String),
    Path {
        path: String,
        id: Option<u32>,
        args: Vec<Ty>,
    },
    Ref {
        mutable: bool,
        inner: Box<Ty>,
    },
    Ptr {
        mutable: bool,
        inner: Box<Ty>,
    },
    Slice(Box<Ty>),
    Array(Box<Ty>, String),
    Tuple(Vec<Ty>),
    /// An unconstrained, single-trait Rust object, identified by rustdoc ID (not the last path segment).
    Dyn {
        id: u32,
        name: String,
    },
    /// Anything else (function pointers, trait objects, `impl Trait`, qualified paths), by the name of its JSON key.
    Other(String),
}

impl Krate {
    /// Vendor paths are machine-specific; navigation and generated comments should name local crate files.
    pub(crate) fn make_spans_portable(&mut self, root: &std::path::Path) {
        use std::path::{Component, Path};

        // Some cargo/rustdoc versions disagree about Windows verbatim disk paths. Do not remove
        // arbitrary path prefixes, normalize parent components, or map expansions outside the crate.
        fn plain(path: &Path) -> &Path {
            #[cfg(windows)]
            if let Some(s) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
                && !s.starts_with("UNC")
            {
                return Path::new(s);
            }
            path
        }

        for item in self.items.values_mut() {
            let Some(file) = &item.file else { continue };
            let path = plain(Path::new(file));
            let relative = if path.is_absolute() {
                let Ok(p) = path.strip_prefix(plain(root)) else { continue };
                p
            } else {
                path
            };
            let parts = relative
                .components()
                .map(|component| match component {
                    Component::Normal(part) => part.to_str(),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>();
            if let Some(parts) = parts.filter(|parts| !parts.is_empty()) {
                item.file = Some(parts.join("/"));
            }
        }
    }

    /// Parses rustdoc's JSON text. The error names what was wrong, for the command to print.
    pub fn parse(text: &str) -> Result<Krate, String> {
        let json = Json::parse(text).map_err(|e| format!("the rustdoc JSON is not valid JSON: {e}"))?;
        let format_version = json.get("format_version").as_u32().ok_or_else(|| {
            "the rustdoc JSON has no `format_version`; is it rustdoc's `--output-format json`?".to_string()
        })?;
        if format_version != SUPPORTED_FORMAT {
            return Err(format!(
                "the rustdoc JSON has format version {format_version}, but this `carrot` reads version {SUPPORTED_FORMAT} \
                 (the format Rust 1.100 writes); pin the toolchain with `[rust] toolchain = \"1.100.0\"`"
            ));
        }
        let root = json.get("root").as_u32().ok_or("the rustdoc JSON has no `root`")?;
        let triple = json.at(&["target", "triple"]).as_str().unwrap_or_default().to_string();
        let mut items = HashMap::new();
        for (key, value) in json.get("index").as_object() {
            let Ok(id) = key.parse::<u32>() else { continue };
            // Items of other crates are never in the index of a `--no-deps` run, but a stray one is not ours.
            if value.get("crate_id").as_u32().unwrap_or(0) != 0 {
                continue;
            }
            items.insert(id, parse_item(id, value));
        }
        let root_item = items.get(&root).ok_or("the rustdoc JSON's root item is missing from its index")?;
        let name = root_item.name.clone().ok_or("the rustdoc JSON's root module has no name")?;
        let version = json.get("crate_version").as_str().map(str::to_string);
        let external_traits = json
            .get("paths")
            .as_object()
            .iter()
            .filter_map(|(id, entry)| {
                if entry.get("crate_id").as_u32().unwrap_or(0) == 0 || entry.get("kind").as_str() != Some("trait") {
                    return None;
                }
                let path =
                    entry.get("path").as_array().iter().map(Json::as_str).collect::<Option<Vec<_>>>()?.join("::");
                Some((id.parse::<u32>().ok()?, path))
            })
            .collect();
        let standard_types = json
            .get("paths")
            .as_object()
            .iter()
            .filter_map(|(id, entry)| {
                if entry.get("crate_id").as_u32().unwrap_or(0) == 0 {
                    return None;
                }
                let path =
                    entry.get("path").as_array().iter().map(Json::as_str).collect::<Option<Vec<_>>>()?.join("::");
                let name = match path.as_str() {
                    "alloc::string::String" => "String",
                    "alloc::vec::Vec" => "Vec",
                    "core::option::Option" => "Option",
                    "core::result::Result" => "Result",
                    "alloc::borrow::Cow" => "Cow",
                    "core::ops::range::Range" => "Range",
                    "core::ops::range::RangeInclusive" => "RangeInclusive",
                    _ => return None,
                };
                Some((id.parse::<u32>().ok()?, name.to_string()))
            })
            .collect();
        Ok(Krate { name, version, format_version, triple, root, items, external_traits, standard_types })
    }

    pub fn item(&self, id: u32) -> Option<&Item> {
        self.items.get(&id)
    }
}

fn parse_item(id: u32, json: &Json) -> Item {
    let name = json.get("name").as_str().map(str::to_string);
    let public = json.get("visibility").as_str() == Some("public");
    // Windows writes `src\lib.rs`; a note should read the same on every platform.
    let file = json.at(&["span", "filename"]).as_str().map(|name| name.replace('\\', "/"));
    let begin = json.at(&["span", "begin"]).as_array();
    let line = begin.first().and_then(Json::as_u32).unwrap_or(0);
    let column = begin.get(1).and_then(Json::as_u32).unwrap_or(0);
    let attrs = parse_attrs(json.get("attrs"));
    let docs = json.get("docs").as_str().map(|text| text.chars().take(4096).collect());
    let inner = json.get("inner");
    let (key, body) = match inner.as_object().first() {
        Some((key, body)) => (key.as_str(), body),
        None => ("", &Json::Null),
    };
    let kind = match key {
        "module" => Kind::Module(ids(body.get("items"))),
        "struct" => Kind::Struct {
            kind: parse_struct_kind(body.get("kind")),
            generic: has_generics(body.get("generics")),
            impls: ids(body.get("impls")),
            params: generic_params(body.get("generics")),
            borrowed: has_lifetimes(body.get("generics")),
        },
        "enum" => Kind::Enum {
            variants: ids(body.get("variants")),
            stripped: body.get("has_stripped_variants").as_bool().unwrap_or(false),
            generic: has_generics(body.get("generics")),
            impls: ids(body.get("impls")),
            params: generic_params(body.get("generics")),
            borrowed: has_lifetimes(body.get("generics")),
        },
        "variant" => Kind::Variant {
            named: !body.at(&["kind", "struct"]).is_null(),
            fields: {
                let kind = body.get("kind");
                let named = kind.get("struct");
                if named.get("has_stripped_fields").as_bool() == Some(true) {
                    None
                } else {
                    let fields = if named.is_null() { kind.get("tuple") } else { named.get("fields") };
                    fields.as_array().iter().map(Json::as_u32).collect()
                }
            },
            plain: body.get("kind").as_str() == Some("plain"),
            discriminant: body.at(&["discriminant", "value"]).as_str().map(str::to_string),
        },
        "struct_field" => Kind::Field(parse_ty(body)),
        "assoc_type" => Kind::Associated((!body.get("type").is_null()).then(|| parse_ty(body.get("type")))),
        "function" => Kind::Function(parse_function(body)),
        "constant" => Kind::Constant {
            ty: parse_ty(body.get("type")),
            expr: body.at(&["const", "expr"]).as_str().unwrap_or_default().to_string(),
            literal: body.at(&["const", "is_literal"]).as_bool().unwrap_or(false),
        },
        "use" => Kind::Use {
            target: body.get("id").as_u32(),
            name: body.get("name").as_str().unwrap_or_default().to_string(),
            glob: body.get("is_glob").as_bool().unwrap_or(false),
        },
        "impl" => {
            let blanket = !body.get("blanket_impl").is_null();
            let synthetic = body.get("is_synthetic").as_bool().unwrap_or(false);
            let for_id = body.at(&["for", "resolved_path", "id"]).as_u32();
            Kind::Impl(ImplDef {
                inherent: body.get("trait").is_null() && !blanket && !synthetic,
                trait_id: body.at(&["trait", "id"]).as_u32(),
                trait_name: body.at(&["trait", "path"]).as_str().map(str::to_owned),
                positive_concrete: !blanket
                    && !synthetic
                    && body.get("is_negative").as_bool() != Some(true)
                    && body.at(&["trait", "args"]).is_null(),
                reflexive_from_blanket: blanket
                    && !synthetic
                    && body.at(&["blanket_impl", "generic"]).as_str() == Some("T")
                    && body.at(&["trait", "args", "angle_bracketed", "args"]).as_array().len() == 1
                    && body.at(&["trait", "args", "angle_bracketed", "args"]).as_array()[0]
                        .at(&["type", "generic"])
                        .as_str()
                        == Some("T")
                    && body.at(&["generics", "params"]).as_array().len() == 1
                    && body.at(&["generics", "params"]).as_array()[0]
                        .at(&["kind", "type", "bounds"])
                        .as_array()
                        .is_empty()
                    && body.at(&["generics", "where_predicates"]).as_array().is_empty(),
                associated: !blanket && !synthetic,
                provided: body
                    .get("provided_trait_methods")
                    .as_array()
                    .iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect(),
                unconditional: body.at(&["generics", "where_predicates"]).as_array().is_empty()
                    && body.at(&["generics", "params"]).as_array().iter().all(|p| {
                        !p.at(&["kind", "type"]).is_null() && p.at(&["kind", "type", "bounds"]).as_array().is_empty()
                    }),
                generic: has_generics(body.get("generics")),
                drop_trait: body.at(&["trait", "path"]).as_str().is_some_and(|p| p.rsplit("::").next() == Some("Drop")),
                for_id,
                target: parse_ty(body.get("for")),
                items: ids(body.get("items")),
            })
        }
        "trait" => Kind::Trait { items: ids(body.get("items")) },
        "type_alias" if owned_collection_alias(body) => Kind::OwnedCollectionAlias,
        "type_alias" => {
            let target = parse_ty(body.get("type"));
            let params = generic_params(body.get("generics"));
            let owned = !has_lifetimes(body.get("generics"))
                && !params.iter().any(|p| matches!(p, GenericParam::Const(_)))
                && !type_contains_reference(&target);
            Kind::TypeAlias { target, params, owned }
        }
        other => Kind::Other(other.to_string()),
    };
    Item { id, name, public, attrs, docs, file, line, column, kind }
}

fn ids(json: &Json) -> Vec<u32> {
    json.as_array().iter().filter_map(Json::as_u32).collect()
}

/// Whether a `generics` object has a type or const parameter. Lifetime parameters do not count: a lifetime has no
/// effect on the C signature.
fn has_lifetimes(generics: &Json) -> bool {
    generics.get("params").as_array().iter().any(|param| !param.get("kind").get("lifetime").is_null())
}

fn has_generics(generics: &Json) -> bool {
    generics.get("params").as_array().iter().any(|param| param.get("kind").get("lifetime").is_null())
}

fn parse_struct_kind(kind: &Json) -> StructKind {
    if kind.as_str() == Some("unit") {
        return StructKind::Unit;
    }
    if !kind.get("tuple").is_null() {
        return StructKind::Tuple;
    }
    let plain = kind.get("plain");
    StructKind::Plain {
        fields: ids(plain.get("fields")),
        stripped: plain.get("has_stripped_fields").as_bool().unwrap_or(false),
    }
}

fn parse_attrs(json: &Json) -> Attrs {
    let mut attrs = Attrs::default();
    for attr in json.as_array() {
        if attr.as_str() == Some("non_exhaustive") || attr.get("other").as_str() == Some("#[non_exhaustive]") {
            attrs.non_exhaustive = true;
        }
        if attr.as_str() == Some("no_mangle") {
            attrs.no_mangle = true;
            continue;
        }
        let repr = attr.get("repr");
        if !repr.is_null() {
            match repr.get("kind").as_str() {
                Some("c") => attrs.repr_c = true,
                Some("transparent") => attrs.repr_other = true,
                _ => {}
            }
            if let Some(int) = repr.get("int").as_str() {
                attrs.repr_int = Some(int.to_string());
            }
            if !repr.get("packed").is_null() || !repr.get("align").is_null() {
                attrs.repr_other = true;
            }
        }
        if let Some(name) = attr.get("export_name").as_str() {
            attrs.no_mangle = true;
            attrs.export_name = Some(name.to_string());
        }
    }
    attrs
}

/// Rust erases lifetime parameters at the ABI, but a safe wrapper cannot turn a temporary into storage
/// valid for the entire process. Check nested arguments and named lifetime bounds before erasing them.
fn mentions_static(value: &Json) -> bool {
    match value {
        Json::Str(s) => s == "'static",
        Json::Arr(items) => items.iter().any(mentions_static),
        Json::Obj(fields) => fields.iter().any(|(_, v)| mentions_static(v)),
        _ => false,
    }
}
/// A generic bound `T: 'static` constrains the contents of the type T, not the
/// duration of an ordinary `&self`/call-scoped borrow. A lifetime obligation
/// involving both 'static and another lifetime can require storage to outlive
/// the call. Keep those cases conservatively blocked until a full lifetime
/// substitution proof is available.
fn static_lifetime_obligation(generics: &Json) -> bool {
    fn named_lifetime(value: &Json) -> bool {
        match value {
            Json::Str(s) => s.starts_with("'") && s != "'static",
            Json::Arr(items) => items.iter().any(named_lifetime),
            Json::Obj(fields) => fields.iter().any(|(_, v)| named_lifetime(v)),
            _ => false,
        }
    }
    mentions_static(generics) && named_lifetime(generics)
}
fn has_borrow(value: &Json) -> bool {
    if !value.get("borrowed_ref").is_null() {
        return true;
    }
    match value {
        Json::Arr(items) => items.iter().any(has_borrow),
        Json::Obj(fields) => fields.iter().any(|(_, v)| has_borrow(v)),
        _ => false,
    }
}
pub(crate) fn is_range_integer(s: &str) -> bool {
    matches!(s, "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize")
}

/// Recognize a single unmodified trait bound with one candidate primitive type argument.
/// Identity is checked using rustdoc's external path table, not a local trait's spelling.
fn known_input_bound(bounds: &[Json]) -> Option<(u32, Ty)> {
    let [bound] = bounds else { return None };
    let bound = bound.get("trait_bound");
    if bound.get("modifier").as_str() != Some("none") || !bound.get("generic_params").as_array().is_empty() {
        return None;
    }
    let tr = bound.get("trait");
    let id = tr.get("id").as_u32()?;
    let args = tr.at(&["args", "angle_bracketed"]);
    if !args.get("constraints").as_array().is_empty() {
        return None;
    }
    let [arg] = args.get("args").as_array() else { return None };
    let ty = parse_ty(arg.get("type"));
    match &ty {
        Ty::Prim(s) if s == "str" || is_range_integer(s) => Some((id, ty)),
        Ty::Slice(e) if matches!(&**e, Ty::Prim(s) if s == "u8") => Some((id, ty)),
        _ => None,
    }
}

/// Select only generic signatures with fully known input bounds. An additional
/// lifetime, associated constraint, HRTB, or unresolved bound prevents inference.
fn known_input_bounds(generics: &Json) -> Vec<(String, u32, Ty)> {
    let mut candidates = Vec::new();
    let where_clause = generics.get("where_predicates").as_array();
    let mut used = vec![false; where_clause.len()];
    for param in generics.get("params").as_array() {
        let kind = param.at(&["kind", "type"]);
        let Some(name) = param.get("name").as_str().filter(|_| !kind.is_null()) else { return vec![] };
        if !kind.get("default").is_null() {
            return vec![];
        }
        let mut bounds = kind.get("bounds").as_array().to_vec();
        for (i, p) in where_clause.iter().enumerate() {
            let predicate = p.get("bound_predicate");
            if predicate.at(&["type", "generic"]).as_str() == Some(name) {
                if !predicate.get("generic_params").as_array().is_empty() {
                    return vec![];
                }
                used[i] = true;
                bounds.extend_from_slice(predicate.get("bounds").as_array());
            }
        }
        let Some((id, ty)) = known_input_bound(&bounds) else { return vec![] };
        candidates.push((name.into(), id, ty));
    }
    if used.iter().any(|u| !u) {
        return vec![];
    }
    candidates
}

fn parse_function(body: &Json) -> Func {
    let sig = body.get("sig");
    let known_input_bounds = known_input_bounds(body.get("generics"));
    let inputs = sig
        .get("inputs")
        .as_array()
        .iter()
        .map(|pair| {
            let pair = pair.as_array();
            let name = pair.first().and_then(Json::as_str).unwrap_or("_").to_string();
            let ty = match pair.get(1) {
                Some(raw)
                    if has_borrow(raw)
                        && (mentions_static(raw) || static_lifetime_obligation(body.get("generics"))) =>
                {
                    Ty::Other("a reference requiring static storage".into())
                }
                Some(raw) if !raw.get("impl_trait").is_null() => {
                    // Rustdoc describes an anonymous input with the same bound as
                    // its synthetic generic parameter; refuse ambiguous matches.
                    let bound = known_input_bound(raw.get("impl_trait").as_array());
                    let candidates: Vec<_> = known_input_bounds
                        .iter()
                        .filter(|(name, id, ty)| {
                            name.starts_with("impl ") && bound.as_ref() == Some(&(*id, ty.clone()))
                        })
                        .collect();
                    match candidates.as_slice() {
                        [(name, _, _)] => Ty::Generic(name.clone()),
                        _ => parse_ty(raw),
                    }
                }
                Some(raw) => parse_ty(raw),
                None => Ty::Other("missing".into()),
            };
            (name, ty)
        })
        .collect();
    let output = match sig.get("output") {
        Json::Null => None,
        // A function that returns `()` writes `null`, but an explicit empty tuple is the same thing.
        other => match parse_ty(other) {
            Ty::Tuple(items) if items.is_empty() => None,
            ty => Some(ty),
        },
    };
    let header = body.get("header");
    let abi = header.get("abi");
    Func {
        inputs,
        output,
        static_result: sig.at(&["output", "borrowed_ref", "lifetime"]).as_str() == Some("'static")
            && sig.at(&["output", "borrowed_ref", "is_mutable"]).as_bool() == Some(false),
        variadic: sig.get("is_c_variadic").as_bool().unwrap_or(false),
        generic: has_generics(body.get("generics")),
        params: generic_params(body.get("generics")),
        known_input_bounds,
        is_async: header.get("is_async").as_bool().unwrap_or(false),
        is_unsafe: header.get("is_unsafe").as_bool().unwrap_or(false),
        abi_c: abi.as_str() == Some("C") || !abi.get("C").is_null(),
    }
}

/// Only project an owned Rust box for positively identified, sized collection aliases. Other aliases (including
/// slices, trait objects and aliases with lifetime/type/const parameters) are not treated as owning pointers.
fn owned_collection_alias(body: &Json) -> bool {
    if !body.at(&["generics", "params"]).as_array().is_empty() {
        return false;
    }
    let ty = body.get("type").get("resolved_path");
    let Some(path) = ty.get("path").as_str() else { return false };
    let path = path.trim_start_matches("::");
    let std_collection = matches!(
        path,
        "std::collections::BTreeMap"
            | "alloc::collections::BTreeMap"
            | "std::collections::HashMap"
            | "std::collections::BTreeSet"
            | "alloc::collections::BTreeSet"
            | "std::collections::HashSet"
            | "std::collections::VecDeque"
            | "alloc::collections::VecDeque"
            | "std::vec::Vec"
            | "alloc::vec::Vec"
    );
    fn owned_arg(arg: &Json) -> bool {
        let t = arg.get("type");
        if t.is_null() {
            return false;
        }
        if t.get("primitive").as_str().is_some_and(|p| p != "str") {
            return true;
        }
        let p = t.get("resolved_path");
        !p.is_null()
            && (p.get("args").is_null()
                || (p.at(&["args", "angle_bracketed", "constraints"]).as_array().is_empty()
                    && !p.at(&["args", "angle_bracketed"]).is_null()
                    && p.at(&["args", "angle_bracketed", "args"]).as_array().iter().all(owned_arg)))
    }
    std_collection && ty.at(&["args", "angle_bracketed", "args"]).as_array().iter().all(owned_arg)
}

/// rustdoc cannot prove the alias's borrowed provenance; do not desugar
/// lifetime-erased references into a checked argument or owning result.
fn type_contains_reference(ty: &Ty) -> bool {
    match ty {
        Ty::Ref { .. } | Ty::Ptr { .. } => true,
        Ty::Array(t, _) | Ty::Slice(t) => type_contains_reference(t),
        Ty::Path { args, .. } | Ty::Tuple(args) => args.iter().any(type_contains_reference),
        _ => false,
    }
}

fn parse_ty(json: &Json) -> Ty {
    let Some((key, body)) = json.as_object().first() else {
        return Ty::Other("missing".to_string());
    };
    match key.as_str() {
        "primitive" => Ty::Prim(body.as_str().unwrap_or_default().to_string()),
        "generic" => Ty::Generic(body.as_str().unwrap_or_default().to_string()),
        "resolved_path" => {
            let args = body
                .at(&["args", "angle_bracketed", "args"])
                .as_array()
                .iter()
                .filter_map(|arg| {
                    let ty = arg.get("type");
                    if ty.is_null() { None } else { Some(parse_ty(ty)) }
                })
                .collect();
            Ty::Path {
                path: body.get("path").as_str().unwrap_or_default().to_string(),
                id: body.get("id").as_u32(),
                args,
            }
        }
        "dyn_trait" => {
            if let [tr] = body.get("traits").as_array()
                && tr.get("generic_params").as_array().is_empty()
                && tr.at(&["trait", "args"]).is_null()
                && let Some(id) = tr.at(&["trait", "id"]).as_u32()
                && let Some(name) = tr.at(&["trait", "path"]).as_str()
            {
                Ty::Dyn { id, name: name.into() }
            } else {
                Ty::Other("a constrained or compound trait object".into())
            }
        }
        "qualified_path"
            if body.at(&["self_type", "generic"]).as_str().is_some()
                && body.get("args").is_null()
                && body.at(&["trait", "args"]).is_null() =>
        {
            // A trait-associated type, resolved in the context of a particular impl, not by unqualified name.
            Ty::Generic(format!(
                "<{} as #{}>::{}",
                body.at(&["self_type", "generic"]).as_str().unwrap_or(""),
                body.at(&["trait", "id"]).as_u32().unwrap_or(u32::MAX),
                body.get("name").as_str().unwrap_or("")
            ))
        }
        "borrowed_ref" => Ty::Ref {
            mutable: body.get("is_mutable").as_bool().unwrap_or(false),
            inner: Box::new(parse_ty(body.get("type"))),
        },
        "raw_pointer" => Ty::Ptr {
            mutable: body.get("is_mutable").as_bool().unwrap_or(false),
            inner: Box::new(parse_ty(body.get("type"))),
        },
        "slice" => Ty::Slice(Box::new(parse_ty(body))),
        "array" => {
            Ty::Array(Box::new(parse_ty(body.get("type"))), body.get("len").as_str().unwrap_or_default().to_string())
        }
        "tuple" => Ty::Tuple(body.as_array().iter().map(parse_ty).collect()),
        other => Ty::Other(other.to_string()),
    }
}

impl Ty {
    /// The last segment of a path type (`core::ffi::c_char` is `c_char`).
    pub fn tail(&self) -> Option<&str> {
        match self {
            Ty::Path { path, .. } => Some(path.rsplit("::").next().unwrap_or(path)),
            _ => None,
        }
    }

    /// A short description for a note: `&str`, `Vec<u8>`, `*const T`.
    pub fn describe(&self) -> String {
        match self {
            Ty::Prim(name) | Ty::Generic(name) => name.clone(),
            Ty::Path { path, args, .. } => {
                let tail = path.rsplit("::").next().unwrap_or(path);
                if args.is_empty() {
                    tail.to_string()
                } else {
                    let args: Vec<String> = args.iter().map(Ty::describe).collect();
                    format!("{tail}<{}>", args.join(", "))
                }
            }
            Ty::Ref { mutable, inner } => format!("&{}{}", if *mutable { "mut " } else { "" }, inner.describe()),
            Ty::Ptr { mutable, inner } => {
                format!("*{} {}", if *mutable { "mut" } else { "const" }, inner.describe())
            }
            Ty::Slice(inner) => format!("[{}]", inner.describe()),
            Ty::Array(inner, len) => format!("[{}; {len}]", inner.describe()),
            Ty::Tuple(items) => {
                let items: Vec<String> = items.iter().map(Ty::describe).collect();
                format!("({})", items.join(", "))
            }
            Ty::Dyn { name, .. } => format!("dyn {name}"),
            Ty::Other(kind) => match kind.as_str() {
                "function_pointer" => "a function pointer".to_string(),
                "dyn_trait" => "a trait object".to_string(),
                "impl_trait" => "`impl Trait`".to_string(),
                other => other.replace('_', " "),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn krate(items: &str) -> String {
        format!(
            r#"{{"root":0,"crate_version":"1.2.3","format_version":{SUPPORTED_FORMAT},"target":{{"triple":"x86_64-unknown-linux-gnu"}},"index":{{{items}}},"paths":{{}},"external_crates":{{}},"includes_private":false}}"#
        )
    }

    const ROOT: &str = r#""0":{"id":0,"crate_id":0,"name":"demo","visibility":"public","span":null,"attrs":[],"inner":{"module":{"is_crate":true,"items":[1],"is_stripped":false}}}"#;

    #[test]
    fn another_format_version_is_refused() {
        let text = krate(ROOT).replace(&format!("\"format_version\":{SUPPORTED_FORMAT}"), "\"format_version\":99");
        let error = Krate::parse(&text).err().unwrap();
        assert!(error.contains("format version 99"), "{error}");
        assert!(error.contains("reads version 61"), "{error}");
    }

    #[test]
    fn text_that_is_not_rustdoc_json_is_refused() {
        assert!(Krate::parse("not json").err().unwrap().contains("not valid JSON"));
        assert!(Krate::parse("{}").err().unwrap().contains("format_version"));
    }

    #[test]
    fn a_function_item_is_read() {
        let function = r#""1":{"id":1,"crate_id":0,"name":"add","visibility":"public","span":{"filename":"src/lib.rs","begin":[3,1],"end":[3,9]},"attrs":["no_mangle"],"inner":{"function":{"sig":{"inputs":[["a",{"primitive":"i32"}],["p",{"raw_pointer":{"is_mutable":true,"type":{"primitive":"u8"}}}]],"output":{"primitive":"i32"},"is_c_variadic":false},"generics":{"params":[{"name":"'a","kind":{"lifetime":{"outlives":[]}}}],"where_predicates":[]},"header":{"is_const":false,"is_unsafe":false,"is_async":false,"abi":{"C":{"unwind":false}}},"has_body":true}}}"#;
        let krate = Krate::parse(&krate(&format!("{ROOT},{function}"))).unwrap();
        assert_eq!(krate.name, "demo");
        assert_eq!(krate.version.as_deref(), Some("1.2.3"));
        let item = krate.item(1).unwrap();
        assert!(item.public && item.attrs.no_mangle);
        assert_eq!(item.line, 3);
        let Kind::Function(function) = &item.kind else { panic!("not a function") };
        assert!(function.abi_c && !function.generic, "a lifetime parameter is not a generic");
        assert_eq!(function.inputs[1].1, Ty::Ptr { mutable: true, inner: Box::new(Ty::Prim("u8".into())) });
        assert_eq!(function.output, Some(Ty::Prim("i32".into())));
    }

    #[test]
    fn source_root_normalizes_only_its_own_spans() {
        let root = std::env::temp_dir().join("path with spaces").join("crate-1.0");
        let mut parsed = Krate::parse(&krate(ROOT)).unwrap();
        for (file, want) in [
            (root.join("src/nested.rs"), "src/nested.rs".to_string()),
            (
                root.with_file_name("crate-1.0-other").join("src/nested.rs"),
                root.with_file_name("crate-1.0-other").join("src/nested.rs").display().to_string(),
            ),
            (root.join("../sibling/src/lib.rs"), root.join("../sibling/src/lib.rs").display().to_string()),
        ] {
            parsed.items.get_mut(&0).unwrap().file = Some(file.display().to_string());
            parsed.make_spans_portable(&root);
            assert_eq!(parsed.item(0).unwrap().file.as_deref(), Some(want.as_str()));
        }
    }

    #[test]
    fn types_are_described_for_notes() {
        let ty = Ty::Path { path: "alloc::vec::Vec".into(), id: Some(7), args: vec![Ty::Prim("u8".into())] };
        assert_eq!(ty.describe(), "Vec<u8>");
        assert_eq!(
            Ty::Ref { mutable: true, inner: Box::new(Ty::Slice(Box::new(Ty::Prim("i32".into())))) }.describe(),
            "&mut [i32]"
        );
        assert_eq!(Ty::Other("function_pointer".into()).describe(), "a function pointer");
    }
}
