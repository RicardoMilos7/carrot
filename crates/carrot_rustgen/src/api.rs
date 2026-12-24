//! From the rustdoc model to the exposed API: which items get a Carrot declaration, which get a shim function, which
//! are skipped and why (`spec/rust-interop.md`, RI3-RI5).
//!
//! The rules are deliberately few. A `#[repr(C)]` struct whose fields are all public and C-compatible is a **value**:
//! Carrot gets the same struct, and the shim passes it through a pointer. Every other struct, and every enum that is
//! not a fieldless enum with an integer representation, is a **handle**: an opaque pointer to a boxed value that the
//! shim creates and frees. A function becomes a shim function when each parameter and its result has one of the
//! shapes of RI4; any other signature is skipped with a note that names the reason. Nothing is guessed.

#[path = "checked/mod.rs"]
mod checked;
mod concrete;
mod dispatch;
#[path = "methods.rs"]
mod methods;
mod names;
mod projection;

use crate::rustdoc::{Func, GenericParam, Item, Kind, Krate, StructKind, Ty};
use crate::specialize::{AsyncBinding, Instantiation, Substitution, Value, fixed_array, same_type};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The words Carrot reserves. A Rust field or parameter that would need one gains a trailing underscore.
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

pub fn carrot_name(name: &str) -> String {
    if KEYWORDS.contains(&name) { format!("{name}_") } else { name.to_string() }
}

/// A name Carrot accepts for a type, constant, or function: not a keyword, not empty, ASCII.
pub(crate) fn is_carrot_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&name)
}

/// `Counter` is `counter`, `Vec2` is `vec2`, `HTTPServer` is `http_server`, `into_total` is unchanged.
pub fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev_lower = i > 0 && (chars[i - 1].is_ascii_lowercase() || chars[i - 1].is_ascii_digit());
            let acronym_end = i > 0
                && chars[i - 1].is_ascii_uppercase()
                && chars.get(i + 1).is_some_and(|next| next.is_ascii_lowercase());
            if prev_lower || acronym_end {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The kind of integer an enumeration is stored as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Int {
    I8,
    I16,
    I32,
    I64,
    Isize,
    U8,
    U16,
    U32,
    U64,
    Usize,
}

impl Int {
    fn parse(name: &str) -> Option<Int> {
        Some(match name {
            "i8" => Int::I8,
            "i16" => Int::I16,
            "i32" => Int::I32,
            "i64" => Int::I64,
            "isize" => Int::Isize,
            "u8" => Int::U8,
            "u16" => Int::U16,
            "u32" => Int::U32,
            "u64" => Int::U64,
            "usize" => Int::Usize,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Int::I8 => "i8",
            Int::I16 => "i16",
            Int::I32 => "i32",
            Int::I64 => "i64",
            Int::Isize => "isize",
            Int::U8 => "u8",
            Int::U16 => "u16",
            Int::U32 => "u32",
            Int::U64 => "u64",
            Int::Usize => "usize",
        }
    }

    fn bytes(self, pointer: u64) -> u64 {
        match self {
            Int::I8 | Int::U8 => 1,
            Int::I16 | Int::U16 => 2,
            Int::I32 | Int::U32 => 4,
            Int::I64 | Int::U64 => 8,
            Int::Isize | Int::Usize => pointer,
        }
    }

    fn range(self, pointer: u64) -> (i128, i128) {
        let bits = self.bytes(pointer) * 8;
        match self {
            Int::I8 | Int::I16 | Int::I32 | Int::I64 | Int::Isize => {
                (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
            }
            _ => (0, (1i128 << bits) - 1),
        }
    }
}

/// A field of a value struct.
pub struct Field {
    pub docs: Option<String>,
    pub location: Option<crate::rustdoc::SourceLocation>,
    /// The name in Rust, for `offset_of!`.
    pub rust_name: String,
    pub ty: Ty,
    pub offset: u64,
    /// The field's Carrot type; filled in once every exposed type is known.
    pub carrot_ty: String,
}

/// What an exposed type is.
pub enum Class {
    /// A `#[repr(C)]` struct passed by pointer and read field by field.
    Value { fields: Vec<Field>, size: u64, align: u64 },
    /// An opaque boxed value.
    Handle,
    /// A fieldless enum with an integer representation: `(variant name, discriminant)` for each variant, and the
    /// name of the Carrot constant that stands for it (empty when another item had the name).
    Enum { int: Int, variants: Vec<(String, i128)>, constants: Vec<String>, repr_layout: bool },
}

pub struct TypeDef {
    pub docs: Option<String>,
    pub id: u32,
    /// The Carrot name, which is the name Rust code uses for it (a re-export's name when it was renamed).
    pub name: String,
    /// `::demo::shapes::Rect`.
    pub rust_path: String,
    pub class: Class,
}

pub struct ConstDef {
    pub docs: Option<String>,
    pub name: String,
    pub carrot_ty: String,
    /// The Carrot literal.
    pub value: String,
}

/// One function of the shim, with everything both sides need.
pub struct Wrapper {
    pub docs: Option<String>,
    /// The exported symbol, which is also the Carrot name.
    pub symbol: String,
    pub shim_params: Vec<(String, String)>,
    pub shim_ret: Option<String>,
    pub carrot_params: Vec<(String, String)>,
    pub carrot_ret: Option<String>,
    /// The statements of the Rust body, the last of them the value returned.
    pub body: Vec<String>,
}

/// A `#[no_mangle] extern "C"` function of the crate: declared on the Carrot side as it is, with no shim.
pub struct DirectFn {
    pub docs: Option<String>,
    pub symbol: String,
    pub params: Vec<(String, String)>,
    pub ret: Option<String>,
}

pub struct Api {
    pub(crate) checked: checked::Checked,
    pub crate_name: String,
    pub crate_version: Option<String>,
    pub consts: Vec<ConstDef>,
    pub variant_docs: BTreeMap<String, String>,
    pub types: Vec<TypeDef>,
    pub wrappers: Vec<Wrapper>,
    pub direct: Vec<DirectFn>,
    /// Whether a wrapper returns a `String` as a C string, so the shim also exports `<crate>_string_free`.
    pub string_free: Option<String>,
    pub async_handles: Vec<String>,
    /// Original type name -> unique nominal tag for a non-owning process-lifetime shared reference.
    pub static_handles: BTreeMap<String, String>,
    pub async_runtime: crate::AsyncRuntime,
    pub notes: Vec<String>,
    pub origins: Vec<(String, crate::rustdoc::SourceLocation)>,
    /// The bytes of a pointer on the target; every `usize` field and pointer is this wide.
    pub pointer_bytes: u64,
}

/// Everything about one public item the walk found.
struct Found {
    id: u32,
    name: String,
    /// The module path from the crate root (`["util"]`), empty for the root.
    path: Vec<String>,
}

/// Reads the crate's public API.
pub fn build(
    krate: &Krate,
    instances: &[Instantiation],
    asynchronous: &[AsyncBinding],
    runtime: crate::AsyncRuntime,
) -> Result<Api, String> {
    let pointer_bytes = pointer_bytes(&krate.triple)?;
    let long_bytes = if krate.triple.contains("windows") { 4 } else { pointer_bytes.min(8) };
    let mut builder = Builder {
        krate,
        pointer_bytes,
        long_bytes,
        notes: Vec::new(),
        classes: HashMap::new(),
        type_names: HashMap::new(),
        in_progress: HashSet::new(),
        names: HashSet::new(),
        type_families: names::support_names(),
        concrete_handles: Vec::new(),
        trait_paths: HashMap::new(),
        shared_receivers: HashSet::new(),
    };
    let found = builder.walk_public();
    builder.type_names = names::type_names(&found, krate);
    // walk_public already records public aliases for traits that live in external crates.
    // Extend this table with local definitions, rather than losing the only path to those aliases.
    for entry in &found {
        if matches!(builder.krate.item(entry.id).map(|i| &i.kind), Some(Kind::Trait { .. })) {
            builder.trait_paths.insert(entry.id, builder.rust_path(entry));
        }
    }
    builder.expose(found, instances, asynchronous, runtime)
}

fn pointer_bytes(triple: &str) -> Result<u64, String> {
    let arch = triple.split('-').next().unwrap_or("");
    match arch {
        "x86_64" | "aarch64" | "arm64" | "arm64e" | "riscv64gc" | "riscv64" | "powerpc64" | "powerpc64le" | "s390x"
        | "loongarch64" | "wasm64" => Ok(8),
        "i686" | "i586" | "i386" | "arm" | "armv7" | "thumbv7em" | "riscv32gc" | "riscv32" | "wasm32" => Ok(4),
        _ => Err(format!(
            "the rustdoc JSON was produced for the target `{triple}`, whose pointer width this tool does not know"
        )),
    }
}

struct ConcreteHandle {
    key: String,
    original: u32,
    synthetic: u32,
    args: Vec<Ty>,
}

struct Builder<'a> {
    krate: &'a Krate,
    pointer_bytes: u64,
    long_bytes: u64,
    notes: Vec<String>,
    /// Memoized classes of the local structs and enums, by item id; `None` is a skipped type.
    classes: HashMap<u32, Option<usize>>,
    /// Planned before classification so traversal of nested fields cannot select a collision winner.
    type_names: HashMap<u32, String>,
    in_progress: HashSet<u32>,
    /// The names already taken in the Carrot module.
    names: HashSet<String>,
    type_families: std::collections::BTreeSet<String>,
    concrete_handles: Vec<ConcreteHandle>,
    trait_paths: HashMap<u32, String>,
    shared_receivers: HashSet<String>,
}

impl<'a> Builder<'a> {
    /// A note about an item, with where Rust declared it: `the function `f` at src/lib.rs:12 was skipped: why`.
    fn skipped(&mut self, item: &Item, what: &str, why: &str) {
        let at = self.location(item);
        self.notes.push(format!("{what}{at} was skipped: {why}"));
    }

    /// A note that is not a skip: `the struct `S` at src/lib.rs:12 ...`.
    fn remark(&mut self, item: &Item, what: &str, text: &str) {
        let at = self.location(item);
        self.notes.push(format!("{what}{at} {text}"));
    }

    fn location(&self, item: &Item) -> String {
        match &item.file {
            Some(file) if item.line > 0 => {
                let relative =
                    std::path::Path::new(file).components().all(|c| matches!(c, std::path::Component::Normal(_)));
                let display = if relative { file.as_str() } else { "<external source>" };
                format!(" at {display}:{}", item.line)
            }
            _ => String::new(),
        }
    }

    // ---- the walk -------------------------------------------------------------------------------------------

    /// Every public type, function, and constant reachable from the crate root, through public modules and `pub
    /// use`, each once, under its shortest public path.
    fn walk_public(&mut self) -> Vec<Found> {
        let mut all = Vec::new();
        let mut visited = HashSet::new();
        let mut path = Vec::new();
        self.walk_module(self.krate.root, &mut path, &mut all, &mut visited);
        // The same item can be public at two paths; keep the shortest, then the first alphabetically.
        let mut best: BTreeMap<u32, Found> = BTreeMap::new();
        for found in all {
            match best.get(&found.id) {
                Some(current)
                    if (current.path.len(), &current.path, &current.name)
                        <= (found.path.len(), &found.path, &found.name) => {}
                _ => {
                    best.insert(found.id, found);
                }
            }
        }
        let mut found: Vec<Found> = best.into_values().collect();
        found.sort_by(|a, b| (&a.path, &a.name, a.id).cmp(&(&b.path, &b.name, b.id)));
        found
    }

    fn walk_module(&mut self, module: u32, path: &mut Vec<String>, out: &mut Vec<Found>, visited: &mut HashSet<u32>) {
        if !visited.insert(module) {
            return;
        }
        let Some(Kind::Module(items)) = self.krate.item(module).map(|item| &item.kind) else { return };
        for &id in items {
            let Some(item) = self.krate.item(id) else { continue };
            if !item.public {
                continue;
            }
            match &item.kind {
                Kind::Module(_) => {
                    if let Some(name) = &item.name {
                        path.push(name.clone());
                        self.walk_module(id, path, out, visited);
                        path.pop();
                    }
                }
                Kind::Use { target, name, glob } => {
                    let Some(target) = target.and_then(|id| self.krate.item(id).map(|item| (id, item))) else {
                        // A public re-export supplies a valid UFCS path even if the original dependency is not
                        // visible to the shim. Do not invent a direct dependency name from a rustdoc display string.
                        if !*glob
                            && let Some(id) = target
                            && self.krate.external_traits.contains_key(id)
                        {
                            let candidate = format!(
                                "::{}::{}",
                                self.krate.name,
                                path.iter().map(String::as_str).chain([name.as_str()]).collect::<Vec<_>>().join("::")
                            );
                            self.trait_paths
                                .entry(*id)
                                .and_modify(|previous| {
                                    if (candidate.matches("::").count(), &candidate)
                                        < (previous.matches("::").count(), previous)
                                    {
                                        previous.clone_from(&candidate);
                                    }
                                })
                                .or_insert(candidate);
                            continue;
                        }
                        self.notes.push(
                            "an item re-exported from another crate was skipped: only the crate's own items are \
                             exposed"
                                .to_string(),
                        );
                        continue;
                    };
                    match (&target.1.kind, glob) {
                        (Kind::Module(_), true) => self.walk_module(target.0, path, out, visited),
                        (Kind::Module(_), false) => {
                            path.push(name.clone());
                            self.walk_module(target.0, path, out, visited);
                            path.pop();
                        }
                        (_, true) => {}
                        (_, false) => out.push(Found { id: target.0, name: name.clone(), path: path.clone() }),
                    }
                }
                Kind::Trait { .. } => {
                    let name = item.name.clone().unwrap_or_default();
                    self.remark(
                        item,
                        &format!("the trait `{name}`"),
                        "has no standalone C value; its concrete implementations are handled separately",
                    );
                    out.push(Found { id, name, path: path.clone() });
                }
                Kind::TypeAlias { .. } => {
                    let name = item.name.clone().unwrap_or_default();
                    self.skipped(item, &format!("the type alias `{name}`"), "use the type it names");
                }
                Kind::Struct { .. }
                | Kind::Enum { .. }
                | Kind::OwnedCollectionAlias
                | Kind::Function(_)
                | Kind::Constant { .. } => {
                    out.push(Found { id, name: item.name.clone().unwrap_or_default(), path: path.clone() });
                }
                _ => {}
            }
        }
    }

    // ---- exposing -------------------------------------------------------------------------------------------

    fn rust_path(&self, found: &Found) -> String {
        let mut path = format!("::{}", self.krate.name);
        for segment in &found.path {
            path.push_str("::");
            path.push_str(segment);
        }
        path.push_str("::");
        path.push_str(&found.name);
        path
    }

    fn expose(
        &mut self,
        found: Vec<Found>,
        instances: &[Instantiation],
        asynchronous: &[AsyncBinding],
        runtime: crate::AsyncRuntime,
    ) -> Result<Api, String> {
        let mut api = Api {
            checked: checked::Checked::default(),
            crate_name: self.krate.name.clone(),
            crate_version: self.krate.version.clone(),
            consts: Vec::new(),
            variant_docs: BTreeMap::new(),
            types: Vec::new(),
            wrappers: Vec::new(),
            direct: Vec::new(),
            string_free: None,
            async_handles: Vec::new(),
            static_handles: BTreeMap::new(),
            async_runtime: runtime,
            notes: Vec::new(),
            origins: Vec::new(),
            pointer_bytes: self.pointer_bytes,
        };
        let prefix = snake(&self.krate.name);
        // Types first: a function's signature needs their classes.
        let mut type_defs: Vec<TypeDef> = Vec::new();
        let mut by_id: HashMap<u32, usize> = HashMap::new();
        for entry in &found {
            let item = self.krate.item(entry.id).expect("a found item is in the index");
            if !matches!(item.kind, Kind::Struct { .. } | Kind::Enum { .. } | Kind::OwnedCollectionAlias) {
                continue;
            }
            self.classify(entry, item, &found, &mut type_defs, &mut by_id);
        }
        // Names of types are claimed before functions and constants, so a clash is reported against the later one.
        api.types = type_defs;
        for d in &api.types {
            self.type_families.extend(names::family(&d.name));
        }
        for def in &api.types {
            if let Some(location) = self.krate.item(def.id).and_then(Item::location) {
                api.origins.push((def.name.clone(), location));
            }
        }
        let mut by_id: HashMap<u32, usize> = api.types.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        for instance in instances.iter().filter(|i| i.methods.is_some()) {
            self.add_concrete_handle(&mut api, &found, &mut by_id, instance)
                .map_err(|why| format!("Rust instantiation `{}`: {why}", instance.alias))?;
        }
        let inferred = self.infer_concrete_handles(&found, &mut api, &mut by_id);
        self.checked_namespace(&mut api, &found, instances, asynchronous);
        self.checked_traits(&mut api);
        self.spell_fields(&mut api, &by_id);
        self.enum_constants(&mut api);
        self.register_checked_records(&mut api, &by_id);

        for entry in &found {
            let item = self.krate.item(entry.id).expect("a found item is in the index");
            match &item.kind {
                Kind::Constant { .. } => self.constant(&mut api, entry, item, &by_id),
                Kind::Function(func) => self.free_function(&mut api, &prefix, entry, item, func, &by_id),
                _ => {}
            }
        }
        // Methods of the exposed types, and a free function for each handle.
        for index in 0..api.types.len() {
            self.methods(&mut api, &prefix, index, &by_id);
            self.variant_constructors(&mut api, &prefix, index, &by_id);
            if matches!(api.types[index].class, Class::Handle) {
                self.handle_free(&mut api, &prefix, index);
            }
        }
        for instance in instances {
            let result = if instance.methods.is_some() {
                self.bind_concrete_methods(&mut api, &prefix, &by_id, instance)
            } else {
                self.specialize_function(&mut api, &prefix, &found, &by_id, instance)
            };
            result.map_err(|message| format!("Rust instantiation `{}`: {message}", instance.alias))?;
        }
        for instance in inferred {
            self.concrete_fields(&mut api, &prefix, &by_id, &instance);
            for name in instance.methods.as_ref().unwrap() {
                let request = Instantiation { methods: Some(vec![name.clone()]), ..instance.clone() };
                if let Err(why) = self.bind_concrete_methods(&mut api, &prefix, &by_id, &request) {
                    self.notes.push(format!("Rust method `{}::{name}` was skipped: {why}", instance.alias));
                }
            }
        }
        for request in asynchronous {
            self.bind_async_function(&mut api, &prefix, &found, &by_id, request)
                .map_err(|why| format!("Rust async binding `{}`: {why}", request.alias))?;
        }
        self.static_methods(&mut api, &prefix);
        if api.string_free.is_some() {
            let symbol = format!("{prefix}_string_free");
            if self.names.contains(&symbol) {
                self.notes.push(format!("`{symbol}` clashes with another name, so strings cannot be freed"));
            }
            self.names.insert(symbol);
        }
        checked::document_types(&mut api, self.krate);
        api.notes = std::mem::take(&mut self.notes);
        Ok(api)
    }

    fn find<'b>(found: &'b [Found], name: &str) -> Option<&'b Found> {
        let mut path = name.rsplit("::");
        let tail = path.next()?;
        found.iter().find(|f| f.name == tail && f.path.iter().rev().map(String::as_str).eq(path.clone()))
    }

    fn concrete_type(&self, found: &[Found], name: &str) -> Result<(Ty, String), String> {
        if let Some((inner, count)) = fixed_array(name) {
            let (ty, rust) = self.concrete_type(found, inner)?;
            return Ok((Ty::Array(Box::new(ty), count.to_string()), format!("[{rust}; {count}]")));
        }
        if name == "()" {
            return Ok((Ty::Tuple(Vec::new()), "()".into()));
        }
        if self.prim_layout(name).is_some() || matches!(name, "bool" | "str") {
            return Ok((Ty::Prim(name.to_string()), name.to_string()));
        }
        if matches!(name, "String" | "std::string::String" | "alloc::string::String") {
            let path = "::std::string::String".to_string();
            let id =
                self.krate.standard_types.iter().filter(|(_, name)| name.as_str() == "String").map(|(id, _)| *id).min();
            return Ok((Ty::Path { path: path.clone(), id, args: Vec::new() }, path));
        }
        let entry = Self::find(found, name).ok_or_else(|| format!("unknown Rust type `{name}`"))?;
        let item = self.krate.item(entry.id).expect("a found type is indexed");
        if !matches!(
            item.kind,
            Kind::Struct { generic: false, borrowed: false, .. } | Kind::Enum { generic: false, borrowed: false, .. }
        ) {
            return Err(format!("`{name}` is not a public lifetime-free concrete Rust struct or enum"));
        }
        if !self.known_sized(item) {
            return Err(format!("Rust type `{name}` has no proven Sized representation"));
        }
        let path = self.rust_path(entry);
        Ok((Ty::Path { path: path.clone(), id: Some(entry.id), args: Vec::new() }, path))
    }

    fn add_concrete_handle(
        &mut self,
        api: &mut Api,
        found: &[Found],
        by_id: &mut HashMap<u32, usize>,
        spec: &Instantiation,
    ) -> Result<(), String> {
        let entry = Self::find(found, &spec.item).ok_or_else(|| format!("no public Rust type `{}`", spec.item))?;
        let item = self.krate.item(entry.id).expect("a found type is indexed");
        let (params, borrowed) = match &item.kind {
            Kind::Struct { params, borrowed, .. } | Kind::Enum { params, borrowed, .. } => (params, *borrowed),
            _ => return Err(format!("`{}` is not a Rust struct or enum", spec.item)),
        };
        if !self.known_sized(item) {
            return Err("this Rust type has no proven Sized handle representation".into());
        }
        if params.is_empty() || borrowed || params.iter().any(|param| matches!(param, GenericParam::Const(_))) {
            return Err(
                "opaque Rust handles require a generic type with only type parameters (no consts or lifetimes)".into(),
            );
        }
        let subst = Substitution::new(params, &spec.args, |name| self.concrete_type(found, name))?;
        let args = subst
            .actual
            .iter()
            .filter_map(|value| match value {
                Value::Type(ty, _) => Some(ty.clone()),
                Value::Const(_) => None,
            })
            .collect::<Vec<_>>();
        // A compiler-produced Sized blanket on the generic declaration may apply only to
        // selected substitutions (e.g. Tail<T: ?Sized>(T) is sized only if T is).
        // Function-only specializations still accept str; opaque owners require sized args.
        fn sized_argument(t: &Ty) -> bool {
            match t {
                Ty::Prim(n) => n != "str",
                Ty::Array(inner, _) => sized_argument(inner),
                Ty::Tuple(items) => items.iter().all(sized_argument),
                Ty::Path { args, .. } => args.iter().all(sized_argument),
                _ => false,
            }
        }
        if !args.iter().all(sized_argument) {
            return Err("opaque Rust handle type arguments must be sized".into());
        }
        let key = spec.alias.clone();
        if self.concrete_handles.iter().any(|h| {
            h.original == entry.id
                && h.args.len() == args.len()
                && h.args.iter().zip(&args).all(|(a, b)| same_type(a, b))
        }) {
            return Err("this concrete Rust type already has a Carrot handle".into());
        }
        if !names::available(&self.type_families, &key) || !self.names.insert(key.clone()) {
            return Err(format!(
                "the Rust binding name `{key}` conflicts with an existing type or generated companion"
            ));
        }
        self.type_families.extend(names::family(&key));
        let synthetic = (1..=u32::MAX)
            .rev()
            .find(|id| !by_id.contains_key(id) && self.krate.item(*id).is_none())
            .ok_or("Rust item ids cannot represent another concrete handle")?;
        let args_rust = subst.actual.iter().map(Value::rust).collect::<Vec<_>>().join(", ");
        let rust_path = format!("{}<{args_rust}>", self.rust_path(entry));
        by_id.insert(synthetic, api.types.len());
        api.types.push(TypeDef {
            id: synthetic,
            name: key.clone(),
            rust_path,
            class: Class::Handle,
            docs: item.docs.clone(),
        });
        if let Some(location) = item.location() {
            api.origins.push((key.clone(), location));
        }
        self.concrete_handles.push(ConcreteHandle { key, original: entry.id, synthetic, args });
        Ok(())
    }

    fn recognized_handle(&self, ty: &Ty) -> Ty {
        self.recognized_type(ty, 0)
    }

    fn recognized_type(&self, ty: &Ty, depth: usize) -> Ty {
        // A chain of Rust aliases (including re-exports) must stay finite and bounded.
        if depth > 24 {
            return Ty::Other("Rust type expansion exceeds the binding limit".into());
        }
        let nested = |t: &Ty| self.recognized_type(t, depth + 1);
        match ty {
            Ty::Path { path, id: Some(id), args } => {
                if let Some(Kind::TypeAlias { target, params, owned: true }) = self.krate.item(*id).map(|i| &i.kind) {
                    let types = params
                        .iter()
                        .filter_map(|p| match p {
                            GenericParam::Type(name) => Some(Ty::Generic(name.clone())),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    if let Some(subst) = Substitution::match_impl(&types, args) {
                        return nested(&subst.apply(target));
                    }
                }
                if let Some(entry) = self.concrete_handles.iter().find(|h| {
                    h.original == *id
                        && h.args.len() == args.len()
                        && h.args.iter().zip(args).all(|(a, b)| same_type(a, b))
                }) {
                    Ty::Path { path: path.clone(), id: Some(entry.synthetic), args: Vec::new() }
                } else {
                    Ty::Path { path: path.clone(), id: Some(*id), args: args.iter().map(nested).collect() }
                }
            }
            Ty::Tuple(items) => Ty::Tuple(items.iter().map(nested).collect()),
            Ty::Array(inner, len) => Ty::Array(Box::new(nested(inner)), len.clone()),
            Ty::Slice(inner) => Ty::Slice(Box::new(nested(inner))),
            Ty::Ref { mutable, inner } => Ty::Ref { mutable: *mutable, inner: Box::new(nested(inner)) },
            Ty::Ptr { mutable, inner } => Ty::Ptr { mutable: *mutable, inner: Box::new(nested(inner)) },
            _ => ty.clone(),
        }
    }

    fn bind_concrete_methods(
        &mut self,
        api: &mut Api,
        prefix: &str,
        by_id: &HashMap<u32, usize>,
        spec: &Instantiation,
    ) -> Result<(), String> {
        let handle = self.concrete_handles.iter().find(|h| h.key == spec.alias).ok_or("missing generic handle")?;
        let item = self.krate.item(handle.original).expect("the concrete handle's Rust type is indexed");
        let impls = match &item.kind {
            Kind::Struct { impls, .. } | Kind::Enum { impls, .. } => impls,
            _ => unreachable!("only a struct or enum can be a concrete handle"),
        };
        let args = handle.args.clone();
        let ty = &api.types[by_id[&handle.synthetic]];
        let rust_type = ty.rust_path.clone();
        let self_ty = Ty::Path { path: rust_type.clone(), id: Some(handle.synthetic), args: Vec::new() };
        for requested in spec.methods.as_ref().expect("concrete handle has a method list") {
            let mut candidates = Vec::new();
            for id in impls {
                let Some(Kind::Impl(block)) = self.krate.item(*id).map(|item| &item.kind) else { continue };
                if !block.inherent {
                    continue;
                }
                let Ty::Path { args: pattern, .. } = &block.target else { continue };
                let Some(mut subst) = Substitution::match_impl(pattern, &args) else { continue };
                subst.resolve_associated(self.krate);
                if let Some(method) = block.items.iter().filter_map(|id| self.krate.item(*id)).find(|item| {
                    item.public && item.name.as_deref() == Some(requested) && matches!(item.kind, Kind::Function(_))
                }) {
                    candidates.push((method, subst));
                }
            }
            let [(method, subst)] = candidates.as_mut_slice() else {
                return Err(format!("no single public inherent method `{requested}` matches this Rust type"));
            };
            let Kind::Function(original) = &method.kind else { unreachable!() };
            subst.resolve_associated(self.krate);
            let mut func = original.clone();
            for (_, ty) in &mut func.inputs {
                *ty = subst.apply(ty);
            }
            func.output = func.output.as_ref().map(|ty| subst.apply(ty));
            let before = api.wrappers.len() + api.checked.rust.len();
            let symbol = format!("{prefix}_{}_{}", snake(&spec.alias), requested);
            let path = format!("<{rust_type}>::{requested}");
            self.function_at(api, method, &func, &symbol, requested, Some(&self_ty), &path, by_id);
            if api.wrappers.len() + api.checked.rust.len() == before {
                return Err(self.notes.pop().unwrap_or_else(|| format!("cannot lower Rust method `{requested}`")));
            }
        }
        Ok(())
    }

    fn bind_async_function(
        &mut self,
        api: &mut Api,
        prefix: &str,
        found: &[Found],
        by_id: &HashMap<u32, usize>,
        spec: &AsyncBinding,
    ) -> Result<(), String> {
        let entry = Self::find(found, &spec.item).ok_or_else(|| format!("no public Rust function `{}`", spec.item))?;
        let item = self.krate.item(entry.id).expect("a found function is indexed");
        let Kind::Function(original) = &item.kind else {
            return Err(format!("`{}` is not a Rust function", spec.item));
        };
        if !original.is_async || original.variadic {
            return Err(format!("`{}` is not a nonvariadic async Rust function", spec.item));
        }
        let mut func = original.clone();
        let mut call_path = self.rust_path(entry);
        if original.generic || !spec.args.is_empty() {
            let subst = Substitution::new(&original.params, &spec.args, |name| self.concrete_type(found, name))?;
            for (_, ty) in &mut func.inputs {
                *ty = subst.apply(ty);
            }
            func.output = func.output.as_ref().map(|ty| subst.apply(ty));
            let args = subst.actual.iter().map(Value::rust).collect::<Vec<_>>().join(", ");
            call_path.push_str(&format!("::<{args}>"));
        }

        let mut start = Lowering::default();
        let mut take_owned = Vec::new();
        for (i, (name, ty)) in func.inputs.iter().enumerate() {
            let ty = self.recognized_handle(ty);
            if matches!(ty, Ty::Ref { .. } | Ty::Ptr { .. }) {
                return Err(format!("parameter `{name}` borrows or points into caller memory; pass owned values"));
            }
            let name = param_name(name, i, &start.names);
            start.names.push(name.clone());
            if ty.tail() == Some("String") && self.is_external(&ty) {
                let len = unique_name(&format!("{name}_len"), &start.names);
                start.names.push(len.clone());
                start.param(&name, "*const u8", "CPtr<u8>");
                start.param(&len, "usize", "usize");
                start.prelude.push(format!(
                    "let {name} = if {len} == 0 {{ ::std::string::String::new() }} else {{ assert!(!{name}.is_null()); ::core::str::from_utf8(unsafe {{ ::core::slice::from_raw_parts({name}, {len}) }}).expect(\"valid UTF-8 input\").to_owned() }};"
                ));
                start.args.push(name);
            } else {
                let setup_start = start.prelude.len();
                self.lower_param(&mut start, api, by_id, &name, &ty)
                    .map_err(|why| format!("parameter `{name}` {why}"))?;
                if matches!(&ty, Ty::Path { id: Some(id), .. } if by_id.get(id).is_some_and(|&index| {
                    matches!(api.types[index].class, Class::Handle)
                })) {
                    take_owned.extend(start.prelude.split_off(setup_start));
                }
            }
        }
        let mut call = format!("{call_path}({})", start.args.join(", "));
        if func.is_unsafe {
            call = format!("unsafe {{ {call} }}");
        }

        let output = func.output.as_ref().map(|ty| self.recognized_handle(ty));
        let kind = match output.as_ref() {
            Some(ty @ Ty::Path { args, .. })
                if self.is_external(ty) && ty.tail() == Some("Result") && args.len() == 2 =>
            {
                AsyncOutput::Result(&args[0])
            }
            Some(ty @ Ty::Path { args, .. })
                if self.is_external(ty) && ty.tail() == Some("Option") && args.len() == 1 =>
            {
                AsyncOutput::Option(&args[0])
            }
            other => AsyncOutput::Plain(other),
        };
        let value = kind.value().map(|ty| self.recognized_handle(ty));
        let repr = self.async_owned_type(api, by_id, value.as_ref())?;
        let rust_future_output = match kind {
            AsyncOutput::Result(_) => format!("::core::result::Result<{repr}, ::std::string::String>"),
            AsyncOutput::Option(_) => format!("::core::option::Option<{repr}>"),
            AsyncOutput::Plain(_) => repr,
        };
        let handle = format!("{prefix}_{}_future", spec.alias);
        let shim_handle = format!("__CarrotRustFuture<{rust_future_output}>");
        let carrot_ptr = format!("CPtr<{handle}>");
        let symbol = format!("{prefix}_{}", spec.alias);

        // These declarations are reserved together: a partial async API is
        // never published if a generated name collides.
        let names = [
            handle.clone(),
            format!("{symbol}_start"),
            format!("{symbol}_poll"),
            format!("{symbol}_is_ready"),
            format!("{symbol}_free"),
        ];
        for name in &names {
            if !self.names.insert(name.clone()) {
                return Err(format!("another item already has the name `{name}`"));
            }
        }
        let future = if matches!(kind, AsyncOutput::Result(_)) {
            format!("async move {{ ({call}).await.map_err(|error| error.to_string()) }}")
        } else {
            format!("async move {{ ({call}).await }}")
        };
        let runtime = unique_name("__carrot_runtime", &start.names);
        let mut body = vec!["__carrot_rust_future_catch(|| {".into()];
        // Move all valid caller-owned handles before a missing runtime or
        // another parameter's conversion can reject the start operation.
        body.append(&mut take_owned);
        body.push(format!(
            "let Some({runtime}) = __CarrotRustRuntime::capture() else {{ return ::core::ptr::null_mut(); }};"
        ));
        body.append(&mut start.prelude);
        body.push(format!("__carrot_rust_future_new({future}, {runtime})"));
        body.push("}).unwrap_or(::core::ptr::null_mut())".into());
        let start_docs = format!(
            "Create a Rust future without waiting for it. Null means argument conversion failed, the required caller runtime was not active, or Rust panicked. {}",
            item.docs.as_deref().unwrap_or("")
        );
        let make = |name: &str, docs: String, args: Lowering, body: Vec<String>| Wrapper {
            docs: Some(docs),
            symbol: name.to_string(),
            shim_params: args.shim,
            shim_ret: args.shim_ret,
            carrot_params: args.carrot,
            carrot_ret: args.carrot_ret,
            body,
        };
        start.returns(&format!("*mut {shim_handle}"), &carrot_ptr);
        api.wrappers.push(make(&names[1], start_docs, start, body));

        let mut poll = Lowering::default();
        poll.param("state", &format!("*mut {shim_handle}"), &carrot_ptr);
        poll.names.push("state".into());
        let mut output = Lowering::default();
        let mut frees_string = false;
        if value.is_none() || matches!(value.as_ref(), Some(Ty::Tuple(items)) if items.is_empty()) {
            output.body.push("let _ = value;".into());
        } else {
            self.lower_result(&mut output, api, by_id, value.as_ref(), "value", &mut frees_string)?;
        }
        if let Some(rust) = output.shim_ret.take() {
            let carrot = output.carrot_ret.take().expect("Rust and Carrot return shapes agree");
            poll.param("result", &format!("*mut {rust}"), &format!("CPtr<{carrot}>"));
            output.body = vec![format!("unsafe {{ result.write({}) }};", output.body.join(" "))];
        } else {
            poll.shim.extend(output.shim);
            poll.carrot.extend(output.carrot);
        }
        let body_has_out_pointer = poll.shim.iter().any(|(name, _)| name == "result");
        let mut poll_body = Vec::new();
        if body_has_out_pointer {
            poll_body.push("if result.is_null() { return -2; }".into());
        }
        if matches!(kind, AsyncOutput::Result(_)) {
            poll.param("error", "*mut *mut ::core::ffi::c_char", "CPtr<CPtr<CChar>>");
            frees_string = true;
        }
        poll.returns("i32", "i32");
        poll_body.push("unsafe { __carrot_rust_future_poll(state, |value| {".into());
        match kind {
            AsyncOutput::Plain(_) => {}
            AsyncOutput::Option(_) => poll_body.push("let Some(value) = value else { return 2; };".into()),
            AsyncOutput::Result(_) => {
                poll_body.push("let value = match value { Ok(value) => value, Err(message) => {".into());
                poll_body.push(r#"if !error.is_null() { let message = message.replace('\0', "�"); error.write(::std::ffi::CString::new(message).expect("no embedded NUL").into_raw()); }"#.into());
                poll_body.push("return -3; } };".into());
            }
        }
        poll_body.extend(output.body);
        poll_body.push("1 }) }".into());
        api.wrappers.push(make(
            &names[2],
            "Poll once without waiting. 0 pending, 1 ready, 2 absent (Option), -1 panic, -2 invalid/already consumed, -3 Rust Err. Result storage is written only on success. Free any error string with the crate string-free function.".into(),
            poll,
            poll_body,
        ));

        let mut ready = Lowering::default();
        ready.param("state", &format!("*const {shim_handle}"), &carrot_ptr);
        ready.returns("u8", "u8");
        api.wrappers.push(make(
            &names[3],
            "Whether the future was notified and can be polled again. This does not mean the result is ready.".into(),
            ready,
            vec!["unsafe { __carrot_rust_future_notified(state) }".into()],
        ));

        let mut free = Lowering::default();
        free.param("state", &format!("*mut {shim_handle}"), &carrot_ptr);
        free.returns("i32", "i32");
        api.wrappers.push(make(&names[4], "Release the handle exactly once. Dropping a pending future requests cancellation by dropping it. 1 released, -1 destructor panicked, -2 null.".into(), free, vec!["unsafe { __carrot_rust_future_free(state) }".into()]));
        if frees_string {
            api.string_free.get_or_insert_with(|| format!("{prefix}_string_free"));
        }
        api.async_handles.push(handle);
        if let Some(location) = item.location() {
            api.origins.push((names[1].clone(), location));
        }
        Ok(())
    }

    fn async_owned_type(&self, api: &Api, by_id: &HashMap<u32, usize>, ty: Option<&Ty>) -> Result<String, String> {
        let Some(ty) = ty else { return Ok("()".into()) };
        match ty {
            Ty::Tuple(items) if items.is_empty() => Ok("()".into()),
            Ty::Prim(name) if name == "bool" || self.prim_layout(name).is_some() => Ok(name.clone()),
            Ty::Path { .. } if ty.tail() == Some("String") && self.is_external(ty) => {
                Ok("::std::string::String".into())
            }
            Ty::Path { id, .. } => {
                if let Some((rust, _)) = self.c_alias(ty) {
                    return Ok(rust);
                }
                id.and_then(|id| by_id.get(&id))
                    .map(|&i| api.types[i].rust_path.clone())
                    .ok_or_else(|| format!("result type `{}` has no owned C ABI representation", ty.describe()))
            }
            _ => Err(format!("result type `{}` has no owned C ABI representation", ty.describe())),
        }
    }

    /// Select a nongeneric public owner, or a previously declared concrete generic owner. Rustdoc
    /// provides the method's own generic parameters; the resulting UFCS call uses rustc to check bounds.
    fn specialize_method(
        &mut self,
        api: &mut Api,
        prefix: &str,
        found: &[Found],
        by_id: &HashMap<u32, usize>,
        spec: &Instantiation,
    ) -> Result<(), String> {
        let (owner, requested) =
            spec.item.rsplit_once("::").ok_or_else(|| format!("no public Rust function `{}`", spec.item))?;
        let (original, exposed, args) = if let Some(handle) = self.concrete_handles.iter().find(|h| h.key == owner) {
            (handle.original, handle.synthetic, handle.args.clone())
        } else {
            let item = Self::find(found, owner).ok_or_else(|| format!("no public Rust type `{owner}`"))?;
            (item.id, item.id, Vec::new())
        };
        let def = by_id
            .get(&exposed)
            .and_then(|i| api.types.get(*i))
            .ok_or_else(|| format!("Rust method owner `{owner}` needs an exposed concrete type"))?;
        let ty = Ty::Path { path: def.rust_path.clone(), id: Some(exposed), args: Vec::new() };
        let symbol = format!("{prefix}_{}_{}", snake(&def.name), spec.alias);
        let path = def.rust_path.clone();
        let Some(Kind::Struct { impls, .. } | Kind::Enum { impls, .. }) = self.krate.item(original).map(|i| &i.kind)
        else {
            return Err(format!("Rust method owner `{owner}` is not a struct or enum"));
        };
        let mut candidates = Vec::new();
        for id in impls {
            let Some(Kind::Impl(block)) = self.krate.item(*id).map(|i| &i.kind) else { continue };
            if !block.inherent || !block.associated || block.for_id != Some(original) {
                continue;
            }
            let Ty::Path { args: pattern, .. } = &block.target else { continue };
            let Some(mut subst) = Substitution::match_impl(pattern, &args) else { continue };
            subst.resolve_associated(self.krate);
            for item in block.items.iter().filter_map(|id| self.krate.item(*id)) {
                if item.public
                    && item.name.as_deref() == Some(requested)
                    && let Kind::Function(method) = &item.kind
                {
                    let mut func = method.clone();
                    for (_, arg) in &mut func.inputs {
                        *arg = subst.apply(arg);
                    }
                    func.output = func.output.as_ref().map(|arg| subst.apply(arg));
                    candidates.push((item, func));
                }
            }
        }
        let [(item, func)] = candidates.as_slice() else {
            return Err(format!("no single public inherent method `{requested}` matches Rust owner `{owner}`"));
        };
        let mut func = func.clone();
        let arguments = self.specialize_signature(&mut func, found, spec)?;
        let call = format!("<{path}>::{requested}::<{arguments}>");
        self.emit_specialization(api, item, &func, &symbol, &spec.alias, Some(&ty), &call, by_id)
    }

    /// The method and free-function paths use the same type/const substitution and Rustc checks.
    fn specialize_signature(&self, func: &mut Func, found: &[Found], spec: &Instantiation) -> Result<String, String> {
        if !func.generic {
            return Err(format!("`{}` has no type or const parameters", spec.item));
        }
        let mut subst = Substitution::new(&func.params, &spec.args, |name| self.concrete_type(found, name))?;
        subst.resolve_associated(self.krate);
        func.generic = false;
        for (_, ty) in &mut func.inputs {
            *ty = subst.apply(ty);
        }
        func.output = func.output.as_ref().map(|ty| subst.apply(ty));
        Ok(subst.actual.iter().map(Value::rust).collect::<Vec<_>>().join(", "))
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_specialization(
        &mut self,
        api: &mut Api,
        item: &Item,
        func: &Func,
        symbol: &str,
        label: &str,
        self_ty: Option<&Ty>,
        call: &str,
        by_id: &HashMap<u32, usize>,
    ) -> Result<(), String> {
        if self.names.contains(symbol) {
            return Err(format!("the Rust binding name `{symbol}` conflicts with an existing declaration"));
        }
        let before = api.wrappers.len() + api.checked.rust.len();
        self.function_at(api, item, func, symbol, label, self_ty, call, by_id);
        if api.wrappers.len() + api.checked.rust.len() == before {
            return Err(self.notes.pop().unwrap_or_else(|| "cannot lower its Rust signature to C".into()));
        }
        // A checked-only specialization still owns its requested name; a later specialization
        // must not silently reuse the same alias for an unrelated raw function.
        self.names.insert(symbol.to_string());
        Ok(())
    }

    fn specialize_function(
        &mut self,
        api: &mut Api,
        prefix: &str,
        found: &[Found],
        by_id: &HashMap<u32, usize>,
        spec: &Instantiation,
    ) -> Result<(), String> {
        let Some(entry) = Self::find(found, &spec.item) else {
            return self.specialize_method(api, prefix, found, by_id, spec);
        };
        let item = self.krate.item(entry.id).expect("a found function is indexed");
        let Kind::Function(original) = &item.kind else {
            return Err(format!("`{}` is not a Rust function", spec.item));
        };
        let mut func = original.clone();
        let args = self.specialize_signature(&mut func, found, spec)?;
        let call = format!("{}::<{args}>", self.rust_path(entry));
        let symbol = format!("{prefix}_{}", spec.alias);
        self.emit_specialization(api, item, &func, &symbol, &spec.alias, None, &call, by_id)
    }

    /// Fills in the Carrot type of every field of every value struct.
    fn spell_fields(&mut self, api: &mut Api, by_id: &HashMap<u32, usize>) {
        let mut spelled = Vec::new();
        for (t, def) in api.types.iter().enumerate() {
            let Class::Value { fields, .. } = &def.class else { continue };
            for (f, field) in fields.iter().enumerate() {
                spelled.push((t, f, self.field_ty(&field.ty, &api.types, by_id)));
            }
        }
        for (t, f, text) in spelled {
            if let Class::Value { fields, .. } = &mut api.types[t].class {
                fields[f].carrot_ty = text;
            }
        }
    }

    fn field_ty(&self, ty: &Ty, types: &[TypeDef], by_id: &HashMap<u32, usize>) -> String {
        match ty {
            Ty::Prim(name) if name == "bool" => "u8".to_string(),
            Ty::Prim(name) => name.clone(),
            Ty::Ptr { inner, .. } | Ty::Ref { inner, .. } => {
                let pointee = self
                    .pointee(inner)
                    .map(|p| p.1)
                    .or_else(|| match &**inner {
                        Ty::Path { id: Some(id), .. } => by_id.get(id).and_then(|&i| {
                            // A pointer into Rust enum storage does not point to a synthetic wire tag.
                            (!matches!(types[i].class, Class::Enum { repr_layout: false, .. }))
                                .then(|| types[i].name.clone())
                        }),
                        _ => None,
                    })
                    .unwrap_or_else(|| "CVoid".to_string());
                format!("CPtr<{pointee}>")
            }
            Ty::Array(inner, len) => format!("[{}; {len}]", self.field_ty(inner, types, by_id)),
            Ty::Path { id, .. } => {
                if let Some(num) = self.c_alias(ty) {
                    return if ty.tail() == Some("c_char") { "CChar".to_string() } else { num.1 };
                }
                id.and_then(|id| by_id.get(&id)).map(|&i| types[i].name.clone()).unwrap_or_default()
            }
            _ => String::new(),
        }
    }

    /// The constants that stand for an enumeration's variants: `KIND_POINT` for `Kind::Point`.
    fn enum_constants(&mut self, api: &mut Api) {
        for def in &mut api.types {
            let Class::Enum { variants, constants, .. } = &mut def.class else { continue };
            let variant_items = match self.krate.item(def.id).map(|i| &i.kind) {
                Some(Kind::Enum { variants, .. }) => variants.as_slice(),
                _ => &[],
            };
            for (i, (variant, _)) in variants.iter().enumerate() {
                let name = format!("{}_{}", snake(&def.name).to_ascii_uppercase(), snake(variant).to_ascii_uppercase());
                if self.names.insert(name.clone()) {
                    if let Some(item) = variant_items.get(i).and_then(|id| self.krate.item(*id)) {
                        if let Some(docs) = &item.docs {
                            api.variant_docs.insert(name.clone(), docs.clone());
                        }
                        if let Some(loc) = item.location() {
                            api.origins.push((name.clone(), loc));
                        }
                    }
                    constants.push(name);
                } else {
                    constants.push(String::new());
                    self.notes.push(format!(
                        "the constant `{name}` for `{}::{variant}` was skipped: another item has the name",
                        def.name
                    ));
                }
            }
        }
    }

    /// Classifies one public struct or enum (memoized), appending a definition when it is exposed. The index into
    /// `defs` is the class memo's value.
    fn classify(
        &mut self,
        entry: &Found,
        item: &Item,
        found: &[Found],
        defs: &mut Vec<TypeDef>,
        by_id: &mut HashMap<u32, usize>,
    ) -> Option<usize> {
        if let Some(done) = self.classes.get(&entry.id) {
            return *done;
        }
        if !self.in_progress.insert(entry.id) {
            return None;
        }
        let result = self.classify_inner(entry, item, found, defs, by_id);
        self.in_progress.remove(&entry.id);
        self.classes.insert(entry.id, result);
        result
    }

    fn classify_inner(
        &mut self,
        entry: &Found,
        item: &Item,
        found: &[Found],
        defs: &mut Vec<TypeDef>,
        by_id: &mut HashMap<u32, usize>,
    ) -> Option<usize> {
        let name = self.type_names.get(&entry.id)?.clone();
        let (kind_word, generic, borrowed) = match &item.kind {
            Kind::Struct { generic, borrowed, .. } => ("struct", *generic, *borrowed),
            Kind::Enum { generic, borrowed, .. } => ("enum", *generic, *borrowed),
            Kind::OwnedCollectionAlias => ("type alias", false, false),
            _ => return None,
        };
        if !self.known_sized(item) {
            self.skipped(
                item,
                &format!("the {kind_word} `{name}`"),
                "Rustdoc provides no Sized witness; a fat pointer has no thin C handle representation",
            );
            return None;
        }
        if borrowed {
            self.skipped(
                item,
                &format!("the {kind_word} `{name}`"),
                "its Rust lifetime would escape through the C ABI",
            );
            return None;
        }
        if generic {
            self.skipped(item, &format!("the {kind_word} `{name}`"), "it is generic, and C has no generics");
            return None;
        }
        if !is_carrot_ident(&name) || !self.names.insert(name.clone()) {
            let why =
                if is_carrot_ident(&name) { "another item has the name" } else { "its name is reserved or invalid" };
            self.skipped(item, &format!("the {kind_word} `{name}`"), why);
            return None;
        }
        let rust_path = self.rust_path(entry);
        let class = match &item.kind {
            Kind::Struct { kind, impls, .. } => self.struct_class(item, kind, impls, found, defs, by_id),
            Kind::Enum { variants, stripped, impls, .. } => self.enum_class(item, variants, *stripped, impls),
            Kind::OwnedCollectionAlias => Class::Handle,
            _ => unreachable!(),
        };
        let index = defs.len();
        defs.push(TypeDef { id: entry.id, name, rust_path, class, docs: item.docs.clone() });
        by_id.insert(entry.id, index);
        Some(index)
    }

    /// Rustdoc describes the reflexive standard-library From blanket instance only for Sized types;
    /// that gives us a positive compiler-checked witness even when every field is hidden.
    fn known_sized(&self, item: &Item) -> bool {
        let Kind::Struct { impls, .. } = &item.kind else { return true };
        impls.iter().filter_map(|id| self.krate.item(*id)).any(|item| {
            let Kind::Impl(block) = &item.kind else { return false };
            block.reflexive_from_blanket
                && block
                    .trait_id
                    .and_then(|id| self.krate.external_traits.get(&id))
                    .is_some_and(|p| p == "core::convert::From")
        })
    }

    fn has_drop(&self, impls: &[u32]) -> bool {
        impls
            .iter()
            .any(|id| self.krate.item(*id).is_some_and(|item| matches!(&item.kind, Kind::Impl(i) if i.drop_trait)))
    }

    fn struct_class(
        &mut self,
        item: &Item,
        kind: &StructKind,
        impls: &[u32],
        found: &[Found],
        defs: &mut Vec<TypeDef>,
        by_id: &mut HashMap<u32, usize>,
    ) -> Class {
        let name = item.name.clone().unwrap_or_default();
        let StructKind::Plain { fields, stripped } = kind else {
            return Class::Handle;
        };
        if !item.attrs.repr_c || item.attrs.repr_other {
            return Class::Handle;
        }
        if *stripped {
            self.remark(
                item,
                &format!("the struct `{name}`"),
                "is `repr(C)` but has private fields, so it is an opaque handle",
            );
            return Class::Handle;
        }
        if self.has_drop(impls) {
            self.remark(item, &format!("the struct `{name}`"), "implements `Drop`, so it is an opaque handle");
            return Class::Handle;
        }
        // Lay the fields out as C does: each at the next multiple of its alignment, the whole padded to the largest.
        let mut laid = Vec::new();
        let (mut offset, mut max_align) = (0u64, 1u64);
        for &field_id in fields {
            let Some(field) = self.krate.item(field_id) else { return Class::Handle };
            let (Kind::Field(ty), Some(field_name)) = (&field.kind, field.name.clone()) else { return Class::Handle };
            if !field.public {
                self.remark(
                    item,
                    &format!("the struct `{name}`"),
                    "is `repr(C)` but has private fields, so it is an opaque handle",
                );
                return Class::Handle;
            }
            let Some((size, align)) = self.layout(ty, found, defs, by_id) else {
                self.remark(
                    item,
                    &format!("the struct `{name}`"),
                    &format!(
                        "is `repr(C)` but its field `{field_name}` has type `{}`, which C cannot hold, so it is an opaque handle",
                        ty.describe()
                    ),
                );
                return Class::Handle;
            };
            offset = offset.next_multiple_of(align);
            laid.push(Field {
                docs: field.docs.clone(),
                location: field.location(),
                rust_name: field_name,
                ty: ty.clone(),
                offset,
                carrot_ty: String::new(),
            });
            offset += size;
            max_align = max_align.max(align);
        }
        Class::Value { fields: laid, size: offset.next_multiple_of(max_align), align: max_align }
    }

    fn enum_class(&mut self, item: &Item, variants: &[u32], stripped: bool, _impls: &[u32]) -> Class {
        let name = item.name.clone().unwrap_or_default();
        let int = match (&item.attrs.repr_int, item.attrs.repr_c) {
            (Some(int), _) => Int::parse(int),
            (None, true) => Some(Int::I32),
            (None, false) => Some(Int::U32),
        };
        let Some(int) = int.filter(|_| !stripped && !item.attrs.repr_other) else {
            return Class::Handle;
        };
        let (low, high) = int.range(self.pointer_bytes);
        let mut list = Vec::new();
        let repr_layout = item.attrs.repr_c || item.attrs.repr_int.is_some();
        if self.has_drop(_impls) {
            return Class::Handle;
        }
        // A non-repr tag describes the ABI, never Rust storage or discriminants.
        let mut next = Some(0i128);
        for (ordinal, &id) in variants.iter().enumerate() {
            let Some(variant) = self.krate.item(id) else { return Class::Handle };
            let Kind::Variant { plain, discriminant, .. } = &variant.kind else { return Class::Handle };
            if variant.attrs.non_exhaustive {
                return Class::Handle;
            }
            if !plain {
                self.remark(item, &format!("the enum `{name}`"), "has variants with fields, so it is an opaque handle");
                return Class::Handle;
            }
            let value = if !repr_layout {
                Some(ordinal as i128)
            } else {
                match discriminant {
                    Some(d) => d.parse::<i128>().ok(),
                    None => next,
                }
            };
            next = value.and_then(|n| n.checked_add(1));
            let (Some(value), Some(variant_name)) = (value.filter(|v| (low..=high).contains(v)), variant.name.clone())
            else {
                return Class::Handle;
            };
            list.push((variant_name, value));
        }
        if list.is_empty() {
            return Class::Handle;
        }
        Class::Enum { int, variants: list, constants: Vec::new(), repr_layout }
    }

    /// The size and alignment of a type held in a `repr(C)` struct, or `None` when C cannot hold it.
    fn layout(
        &mut self,
        ty: &Ty,
        found: &[Found],
        defs: &mut Vec<TypeDef>,
        by_id: &mut HashMap<u32, usize>,
    ) -> Option<(u64, u64)> {
        match ty {
            Ty::Prim(name) => self.prim_layout(name),
            Ty::Ptr { inner, .. } | Ty::Ref { inner, .. } => {
                // A pointer to a slice or `str` is two words.
                if matches!(**inner, Ty::Slice(_)) || matches!(&**inner, Ty::Prim(p) if p == "str") {
                    return None;
                }
                Some((self.pointer_bytes, self.pointer_bytes))
            }
            Ty::Array(inner, len) => {
                let (size, align) = self.layout(inner, found, defs, by_id)?;
                let len = len.parse::<u64>().ok()?;
                Some((size * len, align))
            }
            Ty::Path { id, .. } => {
                if let Some(num) = self.c_alias(ty) {
                    return self.prim_layout(&num.1);
                }
                let id = (*id)?;
                let entry = found.iter().find(|f| f.id == id)?;
                let item = self.krate.item(id)?;
                let index = self.classify(entry, item, found, defs, by_id)?;
                match &defs[index].class {
                    Class::Value { size, align, .. } => Some((*size, *align)),
                    Class::Enum { repr_layout: false, .. } => None,
                    Class::Enum { int, .. } => {
                        let bytes = int.bytes(self.pointer_bytes);
                        Some((bytes, bytes))
                    }
                    Class::Handle => None,
                }
            }
            _ => None,
        }
    }

    fn prim_layout(&self, name: &str) -> Option<(u64, u64)> {
        let size = match name {
            "i8" | "u8" | "bool" => 1,
            "i16" | "u16" => 2,
            "i32" | "u32" | "f32" => 4,
            "i64" | "u64" | "f64" => 8,
            "isize" | "usize" => self.pointer_bytes,
            _ => return None,
        };
        Some((size, size))
    }

    /// `c_int` and its relatives (`core::ffi::c_int`, `std::os::raw::c_int`, `libc`'s): the Rust spelling and the
    /// fixed-width primitive they are on this target. `c_void` is not a number.
    fn c_alias(&self, ty: &Ty) -> Option<(String, String)> {
        let Ty::Path { id, .. } = ty else { return None };
        if id.is_some_and(|id| self.krate.item(id).is_some()) {
            return None;
        }
        let tail = ty.tail()?;
        let long = if self.long_bytes == 4 { ("i32", "u32") } else { ("i64", "u64") };
        let prim = match tail {
            "c_char" | "c_schar" => "i8",
            "c_uchar" => "u8",
            "c_short" => "i16",
            "c_ushort" => "u16",
            "c_int" => "i32",
            "c_uint" => "u32",
            "c_long" => long.0,
            "c_ulong" => long.1,
            "c_longlong" => "i64",
            "c_ulonglong" => "u64",
            "c_float" => "f32",
            "c_double" => "f64",
            _ => return None,
        };
        Some((format!("::core::ffi::{tail}"), prim.to_string()))
    }

    // ---- constants ------------------------------------------------------------------------------------------

    fn constant(&mut self, api: &mut Api, entry: &Found, item: &Item, by_id: &HashMap<u32, usize>) {
        let Kind::Constant { ty, expr, literal } = &item.kind else { return };
        let name = if entry.path.is_empty() {
            entry.name.clone()
        } else {
            format!("{}_{}", entry.path.join("_").to_ascii_uppercase(), entry.name)
        };
        let skip = |this: &mut Self, why: String| {
            this.skipped(item, &format!("the constant `{name}`"), &why);
        };
        if !is_carrot_ident(&name) {
            return skip(self, "its name is reserved or invalid".into());
        }
        let Some((carrot_ty, value)) = literal.then(|| self.const_value(ty, expr)).flatten() else {
            // Never copy an initializer expression into generated code: ask Rust for the evaluated constant
            // by its accessible public path, and pass the result through ordinary result/ownership lowering.
            let symbol = format!("{}_get_{}", snake(&self.krate.name), snake(&name));
            let source = format!("(|| {})", self.rust_path(entry));
            let getter = Func { output: Some(ty.clone()), ..Default::default() };
            return self.function_at(api, item, &getter, &symbol, &name, None, &source, by_id);
        };
        if !self.names.insert(name.clone()) {
            return skip(self, "another item has the name".into());
        }
        if let Some(location) = item.location() {
            api.origins.push((name.clone(), location));
        }
        api.consts.push(ConstDef { name, carrot_ty, value, docs: item.docs.clone() });
    }

    /// A constant's Carrot type and literal, from its Rust type and source text.
    fn const_value(&self, ty: &Ty, expr: &str) -> Option<(String, String)> {
        let expr = expr.trim();
        match ty {
            Ty::Prim(name) if name == "bool" && (expr == "true" || expr == "false") => {
                Some(("bool".into(), expr.to_string()))
            }
            Ty::Prim(name) if Int::parse(name).is_some() => {
                let text = expr.replace('_', "");
                let (negative, digits) = match text.strip_prefix('-') {
                    Some(rest) => (true, rest.to_string()),
                    None => (false, text),
                };
                let digits = strip_suffix(&digits, name);
                let value = if let Some(hex) = digits.strip_prefix("0x") {
                    i128::from_str_radix(hex, 16).ok()?
                } else if let Some(bin) = digits.strip_prefix("0b") {
                    i128::from_str_radix(bin, 2).ok()?
                } else if let Some(oct) = digits.strip_prefix("0o") {
                    i128::from_str_radix(oct, 8).ok()?
                } else {
                    digits.parse::<i128>().ok()?
                };
                let value = if negative { -value } else { value };
                let int = Int::parse(name)?;
                let (low, high) = int.range(self.pointer_bytes);
                (low..=high).contains(&value).then(|| (name.clone(), value.to_string()))
            }
            Ty::Prim(name) if name == "f32" || name == "f64" => {
                let text = strip_suffix(&expr.replace('_', ""), name);
                let value: f64 = text.parse().ok()?;
                if !value.is_finite() {
                    return None;
                }
                // A literal like `2` is `2.0` in Rust; Carrot wants the point.
                let shown = if text.contains(['.', 'e', 'E']) { text } else { format!("{text}.0") };
                Some((name.clone(), shown))
            }
            Ty::Ref { inner, .. } if matches!(&**inner, Ty::Prim(p) if p == "str") => {
                Some(("str".into(), carrot_string(&rust_string_literal(expr)?)))
            }
            _ => None,
        }
    }

    // ---- types, methods, and functions ----------------------------------------------------------------------

    fn handle_free(&mut self, api: &mut Api, prefix: &str, index: usize) {
        let def = &api.types[index];
        let base = format!("{prefix}_{}_free", snake(&def.name));
        let mut symbol = base.clone();
        let mut i = 1u32;
        while !self.names.insert(symbol.clone()) {
            symbol = format!("{base}_{i}");
            i += 1;
        }
        if symbol != base {
            self.notes.push(format!("release Rust `{}` with `{symbol}`; another item is named `{base}`", def.name));
        }
        api.checked.drops.insert(def.id, symbol.clone());
        let ty = def.rust_path.clone();
        api.wrappers.push(Wrapper {
            docs: Some(format!("Release the Rust `{}` handle. Do not reuse it afterward.", def.name)),
            symbol,
            shim_params: vec![("this".into(), format!("*mut {ty}"))],
            shim_ret: None,
            carrot_params: vec![("this".into(), format!("CPtr<{}>", def.name))],
            carrot_ret: None,
            body: vec!["if !this.is_null() { drop(unsafe { ::std::boxed::Box::from_raw(this) }); }".to_string()],
        });
    }

    fn free_function(
        &mut self,
        api: &mut Api,
        prefix: &str,
        entry: &Found,
        item: &Item,
        func: &Func,
        by_id: &HashMap<u32, usize>,
    ) {
        // `extern "C"` with `#[no_mangle]`: it already has a C symbol, so Carrot declares it as it is.
        if func.abi_c && item.attrs.no_mangle {
            self.direct_function(api, item, func, &entry.name);
            return;
        }
        let mut symbol = prefix.to_string();
        for segment in &entry.path {
            symbol.push('_');
            symbol.push_str(segment);
        }
        symbol.push('_');
        symbol.push_str(&entry.name);
        let rust_path = self.rust_path(entry);
        self.function_at(api, item, func, &symbol, &entry.name, None, &rust_path, by_id);
    }

    fn direct_function(&mut self, api: &mut Api, item: &Item, func: &Func, name: &str) {
        let symbol = item.attrs.export_name.clone().unwrap_or_else(|| name.to_string());
        let skip = |this: &mut Self, why: String| {
            this.skipped(item, &format!("the function `{symbol}`"), &why);
        };
        if func.generic || func.is_async || func.variadic {
            return skip(self, "it is generic, async, or variadic".into());
        }
        if !is_carrot_ident(&symbol) {
            return skip(self, "its name is reserved or invalid".into());
        }
        let mut params: Vec<(String, String)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for (i, (param, ty)) in func.inputs.iter().enumerate() {
            let Some(carrot) = self.direct_ty(ty) else {
                return skip(
                    self,
                    format!("its parameter `{param}` has type `{}`, which C cannot pass", ty.describe()),
                );
            };
            let name = param_name(param, i, &names);
            names.push(name.clone());
            params.push((name, carrot));
        }
        let ret = match &func.output {
            None => None,
            Some(ty) => match self.direct_ty(ty) {
                Some(carrot) => Some(carrot),
                None => return skip(self, format!("its result has type `{}`, which C cannot return", ty.describe())),
            },
        };
        if !self.names.insert(symbol.clone()) {
            return skip(self, "another item has the name".into());
        }
        if let Some(location) = item.location() {
            api.origins.push((symbol.clone(), location));
        }
        api.direct.push(DirectFn { symbol, params, ret, docs: item.docs.clone() });
    }

    /// The Carrot spelling of a type in the signature of a `#[no_mangle] extern "C"` function.
    fn direct_ty(&self, ty: &Ty) -> Option<String> {
        match ty {
            Ty::Prim(name) if name == "bool" => Some("u8".into()),
            Ty::Prim(name) if self.prim_layout(name).is_some() => Some(name.clone()),
            Ty::Ptr { inner, .. } => {
                let pointee = self.pointee(inner).map(|p| p.1).unwrap_or_else(|| "CVoid".to_string());
                Some(format!("CPtr<{pointee}>"))
            }
            Ty::Path { .. } => {
                if let Some(num) = self.c_alias(ty) {
                    return Some(if ty.tail() == Some("c_char") { "CChar".to_string() } else { num.1 });
                }
                None
            }
            _ => None,
        }
    }

    /// A pointee's Rust and Carrot spelling when it is exactly the type behind the pointer. `None` for a type the
    /// shim cannot name on the Carrot side (a type this crate does not expose, a slice, a trait object).
    fn pointee(&self, ty: &Ty) -> Option<(String, String)> {
        match ty {
            Ty::Prim(name) if name == "bool" => Some(("bool".into(), "u8".into())),
            Ty::Prim(name) if self.prim_layout(name).is_some() => Some((name.clone(), name.clone())),
            Ty::Path { .. } => {
                if self.is_external(ty) && ty.tail() == Some("c_void") {
                    return Some(("::core::ffi::c_void".into(), "CVoid".into()));
                }
                if let Some(num) = self.c_alias(ty) {
                    let rust = format!("::core::ffi::{}", ty.tail()?);
                    let carrot = if ty.tail() == Some("c_char") { "CChar".to_string() } else { num.1 };
                    return Some((rust, carrot));
                }
                None
            }
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn function_at(
        &mut self,
        api: &mut Api,
        item: &Item,
        func: &Func,
        symbol: &str,
        label: &str,
        self_ty: Option<&Ty>,
        rust_path: &str,
        by_id: &HashMap<u32, usize>,
    ) {
        let skip = |this: &mut Self, why: String| {
            this.skipped(item, &format!("the function `{label}`"), &why);
        };
        if func.generic {
            if let Some(concrete) = self.known_input_specialization(func, false) {
                self.function_at(api, item, &concrete, symbol, label, self_ty, rust_path, by_id);
                // Do not steal a genuine public function or method's spelling.
                let inclusive = item.name.as_ref().map(|n| format!("{n}_inclusive"));
                if !self.krate.items.values().any(|i| i.name.is_some() && i.name == inclusive)
                    && let Some(variant) = self.known_input_specialization(func, true)
                {
                    self.function_at(
                        api,
                        item,
                        &variant,
                        &format!("{symbol}_inclusive"),
                        label,
                        self_ty,
                        rust_path,
                        by_id,
                    );
                }
                return;
            }
            return skip(self, "it is generic, and C has no generics".into());
        }
        if func.is_async {
            return skip(self, "it is `async`".into());
        }
        if func.variadic {
            return skip(self, "it is variadic".into());
        }
        if !is_carrot_ident(symbol) {
            return skip(self, "its name is reserved or invalid".into());
        }
        if self.expand_dyn(api, item, func, symbol, label, self_ty, rust_path, by_id) {
            return;
        }
        let checked = self.checked_function(api, item, func, symbol, self_ty, rust_path, by_id, func.static_result);
        if !checked {
            self.project_borrowed_result(api, item, func, symbol, self_ty, rust_path, by_id);
        }
        let skip = |this: &mut Self, why: String| {
            if !checked {
                this.skipped(item, &format!("the function `{label}`"), &why);
            }
        };
        let mut lowering = Lowering::default();
        for (i, (name, ty)) in func.inputs.iter().enumerate() {
            let ty = self.recognized_handle(&substitute_self(ty, self_ty));
            let name = if name == "self" {
                unique_name("this", &lowering.names)
            } else {
                param_name(name, i, &lowering.names)
            };
            lowering.names.push(name.clone());
            if let Err(why) = self.lower_param(&mut lowering, api, by_id, &name, &ty) {
                return skip(self, format!("its parameter `{name}` {why}"));
            }
        }
        // A raw result must never borrow one of the temporary enums reconstructed from ABI tags.
        if !func.static_result && matches!(func.output,Some(Ty::Ref{..} | Ty::Ptr{..})) &&
            func.inputs.iter().any(|(_,ty)| matches!(substitute_self(ty,self_ty),Ty::Ref{inner,..} if matches!(*inner,Ty::Path{id:Some(id),..} if by_id.get(&id).is_some_and(|&i| matches!(api.types[i].class,Class::Enum{..}))))) {
            return skip(self,"a borrowed result could refer to a temporary enum tag".into());
        }
        let output = func.output.as_ref().map(|ty| self.recognized_handle(&substitute_self(ty, self_ty)));
        let call = format!("{rust_path}({})", lowering.args.join(", "));
        let call = if func.is_unsafe { format!("unsafe {{ {call} }}") } else { call };
        let mut string_result = false;
        if let Err(why) = self.lower_result(&mut lowering, api, by_id, output.as_ref(), &call, &mut string_result) {
            return skip(self, format!("its result {why}"));
        }
        if !self.names.insert(symbol.to_string()) {
            return skip(self, "another item has the name".into());
        }
        if string_result {
            api.string_free.get_or_insert_with(|| format!("{}_string_free", snake(&self.krate.name)));
        }
        let mut docs = item.docs.clone();
        if func.static_result
            && let Some(Ty::Ref { mutable: false, inner }) = &output
            && let Ty::Path { id: Some(id), .. } = inner.as_ref()
            && let Some(&i) = by_id.get(id)
            && matches!(api.types[i].class, Class::Handle | Class::Value { .. })
        {
            let base = api.types[i].name.clone();
            let stat = api.static_handles.entry(base.clone()).or_insert_with(|| {
                let mut name = format!("{base}StaticRef");
                while !self.names.insert(name.clone()) {
                    name.push('_');
                }
                name
            });
            lowering.carrot_ret = Some(format!("CPtr<{stat}>"));
            let doc = docs.get_or_insert_with(String::new);
            if !doc.is_empty() {
                doc.push_str("\n\n");
            }
            doc.push_str("Returns a shared handle to Rust-owned static storage. It remains valid for the life of the process; never free or mutate it.");
        }
        let result_name = unique_name("__carrot_return", &lowering.names);
        let Lowering { shim, carrot, prelude, shim_ret, carrot_ret, mut body, writeback, .. } = lowering;
        if !writeback.is_empty() {
            // Complete the Rust call before publishing in/out tags to the caller, including with a separate result.
            let value = format!("let {result_name} = {{ {} }};", body.join("\n    "));
            body = vec![value];
            body.extend(writeback);
            body.push(result_name);
        }
        let mut statements = prelude;
        statements.extend(body);
        if let Some(location) = item.location() {
            api.origins.push((symbol.to_string(), location));
        }
        api.wrappers.push(Wrapper {
            docs,
            symbol: symbol.to_string(),
            shim_params: shim,
            shim_ret,
            carrot_params: carrot,
            carrot_ret,
            body: statements,
        });
    }

    /// The shape of one parameter (RI4). `Err` is the end of a sentence that starts with the parameter's name.
    fn lower_param(
        &mut self,
        out: &mut Lowering,
        api: &Api,
        by_id: &HashMap<u32, usize>,
        name: &str,
        ty: &Ty,
    ) -> Result<(), String> {
        let class_of = |ty: &Ty| -> Option<&TypeDef> {
            let Ty::Path { id: Some(id), .. } = ty else { return None };
            by_id.get(id).map(|&i| &api.types[i])
        };
        let unsupported = |ty: &Ty| format!("has type `{}`, which has no C form", ty.describe());
        if let Some((scalar, inclusive)) = self.range_input(ty) {
            let end = unique_name(&format!("{name}_end"), &out.names);
            out.names.push(end.clone());
            out.param(name, scalar, scalar);
            out.param(&end, scalar, scalar);
            out.args.push(format!("{name}..{}{end}", if inclusive { "=" } else { "" }));
            return Ok(());
        }
        match ty {
            Ty::Prim(p) if p == "bool" => {
                out.param(name, "u8", "u8");
                out.args.push(format!("{name} != 0"));
            }
            Ty::Prim(p) if p == "char" => {
                // Rust's char is not a C ABI scalar. Transport a u32 and validate before constructing it.
                out.param(name, "u32", "u32");
                out.args.push(format!("::core::char::from_u32({name}).expect(\"invalid Unicode scalar\")"));
            }
            Ty::Prim(p) if self.prim_layout(p).is_some() => {
                out.param(name, p, p);
                out.args.push(name.to_string());
            }
            Ty::Prim(_) => return Err(unsupported(ty)),
            Ty::Ref { mutable: false, inner } if matches!(&**inner, Ty::Prim(p) if p == "str") => {
                self.text_param(out, name, false);
            }
            Ty::Ref { mutable, inner } if matches!(**inner, Ty::Slice(_)) => {
                let Ty::Slice(elem) = &**inner else { unreachable!() };
                let (rust, carrot) = self.element(elem, api, by_id).ok_or_else(|| unsupported(ty))?;
                let (pointer, call) =
                    if *mutable { ("*mut", "from_raw_parts_mut") } else { ("*const", "from_raw_parts") };
                out.param(name, &format!("{pointer} {rust}"), &format!("CPtr<{carrot}>"));
                out.param(&format!("{name}_len"), "usize", "usize");
                out.prelude.push(format!("let {name} = unsafe {{ ::core::slice::{call}({name}, {name}_len) }};"));
                out.args.push(name.to_string());
            }
            Ty::Ref { mutable: false, inner }
                if class_of(inner).is_some_and(|d| matches!(d.class, Class::Enum { .. })) =>
            {
                // A pointer into Rust enum storage cannot cross; reconstruct a validated local for the call.
                self.lower_param(out, api, by_id, name, inner)?;
                *out.args.last_mut().expect("a lowered enum argument") = format!("&{name}");
            }
            Ty::Ref { mutable: true, inner }
                if class_of(inner).is_some_and(|d| matches!(d.class, Class::Enum { .. })) =>
            {
                let def = class_of(inner).expect("matched an enum");
                let Class::Enum { int, variants, .. } = &def.class else { unreachable!() };
                let rust = &def.rust_path;
                out.param(name, &format!("*mut {}", int.name()), &format!("CPtr<{}>", int.name()));
                let var = unique_name(&format!("__carrot_enum_{name}"), &out.names);
                out.names.push(var.clone());
                let read = variants.iter().map(|(v, n)| format!("{n} => {rust}::{v},")).collect::<Vec<_>>().join(" ");
                let write = variants.iter().map(|(v, n)| format!("{rust}::{v} => {n},")).collect::<Vec<_>>().join(" ");
                out.prelude
                    .push(format!("let {name} = unsafe {{ {name}.as_mut() }}.expect(\"`{name}` must not be null\");"));
                out.prelude.push(format!(
                    "let mut {var}=match *{name} {{ {read} _=>panic!(\"invalid enum tag for {}\"), }};",
                    def.name
                ));
                out.args.push(format!("&mut {var}"));
                out.writeback.push(format!("#[allow(unreachable_patterns)] {{ *{name}=match {var} {{ {write} _=>panic!(\"unrecognized Rust enum variant\"), }}; }}"));
            }
            Ty::Ref { mutable, inner } => {
                let (rust, carrot) = self.element(inner, api, by_id).ok_or_else(|| unsupported(ty))?;
                let (pointer, access) = if *mutable { ("*mut", "as_mut") } else { ("*const", "as_ref") };
                out.param(name, &format!("{pointer} {rust}"), &format!("CPtr<{carrot}>"));
                out.prelude.push(format!(
                    "let {name} = unsafe {{ {name}.{access}() }}.expect(\"`{name}` must not be null\");"
                ));
                out.args.push(name.to_string());
            }
            Ty::Ptr { mutable, inner } => {
                let (rust, carrot) =
                    self.pointee(inner).or_else(|| self.element(inner, api, by_id)).ok_or_else(|| unsupported(ty))?;
                let pointer = if *mutable { "*mut" } else { "*const" };
                out.param(name, &format!("{pointer} {rust}"), &format!("CPtr<{carrot}>"));
                out.args.push(name.to_string());
            }
            Ty::Path { .. } if ty.tail() == Some("String") && self.is_external(ty) => {
                self.text_param(out, name, true);
            }
            Ty::Path { .. } => {
                if let Some(num) = self.c_alias(ty) {
                    let carrot = if ty.tail() == Some("c_char") { "CChar".to_string() } else { num.1 };
                    out.param(name, &num.0, &carrot);
                    out.args.push(name.to_string());
                    return Ok(());
                }
                let def = class_of(ty).ok_or_else(|| unsupported(ty))?;
                match &def.class {
                    Class::Handle => {
                        out.param(name, &format!("*mut {}", def.rust_path), &format!("CPtr<{}>", def.name));
                        out.prelude.push(format!("assert!(!{name}.is_null(), \"`{name}` must not be null\");"));
                        out.prelude.push(format!("let {name} = *unsafe {{ ::std::boxed::Box::from_raw({name}) }};"));
                        out.args.push(name.to_string());
                    }
                    Class::Value { .. } => {
                        out.param(name, &format!("*const {}", def.rust_path), &format!("CPtr<{}>", def.name));
                        out.prelude.push(format!("assert!(!{name}.is_null(), \"`{name}` must not be null\");"));
                        out.prelude.push(format!("let {name} = unsafe {{ {name}.read() }};"));
                        out.args.push(name.to_string());
                    }
                    Class::Enum { int, variants, .. } => {
                        out.param(name, int.name(), int.name());
                        let arms: Vec<String> =
                            variants.iter().map(|(v, value)| format!("{value} => {}::{v},", def.rust_path)).collect();
                        out.prelude.push(format!(
                            "let {name} = match {name} {{ {} _ => panic!(\"`{name}` is not a `{}` value: {{}}\", {name}), }};",
                            arms.join(" "),
                            def.name
                        ));
                        out.args.push(name.to_string());
                    }
                }
            }
            _ => return Err(unsupported(ty)),
        }
        Ok(())
    }

    /// `&str` and `String` parameters: a pointer and a byte length, checked as UTF-8.
    fn text_param(&mut self, out: &mut Lowering, name: &str, owned: bool) {
        out.param(name, "*const u8", "CPtr<u8>");
        out.param(&format!("{name}_len"), "usize", "usize");
        let own = if owned { ".to_owned()" } else { "" };
        out.prelude.push(format!(
            "let {name} = ::core::str::from_utf8(unsafe {{ ::core::slice::from_raw_parts({name}, {name}_len) }}).expect(\"`{name}` must be valid UTF-8\"){own};"
        ));
        out.args.push(name.to_string());
    }

    /// The type behind a reference or the element of a slice: a number, `bool`, or a type this crate exposes as a
    /// value or a handle (never an enum, whose invalid bit patterns a pointer could not rule out).
    fn element(&self, ty: &Ty, api: &Api, by_id: &HashMap<u32, usize>) -> Option<(String, String)> {
        if let Some(found) = self.pointee(ty) {
            return Some(found);
        }
        let Ty::Path { id: Some(id), .. } = ty else { return None };
        let def = &api.types[*by_id.get(id)?];
        match def.class {
            Class::Enum { .. } => None,
            _ => Some((def.rust_path.clone(), def.name.clone())),
        }
    }

    fn is_external(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Path { id, .. } if id.is_none_or(|id| {
            self.krate.item(id).is_none() && !self.concrete_handles.iter().any(|entry| entry.synthetic == id)
        }))
    }

    /// The shape of the result (RI4).
    fn lower_result(
        &mut self,
        out: &mut Lowering,
        api: &Api,
        by_id: &HashMap<u32, usize>,
        ty: Option<&Ty>,
        call: &str,
        string_result: &mut bool,
    ) -> Result<(), String> {
        let Some(ty) = ty else {
            out.body.push(format!("{call};"));
            return Ok(());
        };
        let unsupported = |ty: &Ty| format!("has type `{}`, which has no C form", ty.describe());
        match ty {
            Ty::Prim(p) if p == "bool" => {
                out.returns("u8", "u8");
                out.body.push(format!("u8::from({call})"));
            }
            Ty::Prim(p) if p == "char" => {
                out.returns("u32", "u32");
                out.body.push(format!("{call} as u32"));
            }
            Ty::Prim(p) if self.prim_layout(p).is_some() => {
                out.returns(p, p);
                out.body.push(call.to_string());
            }
            Ty::Ref { mutable, inner } | Ty::Ptr { mutable, inner } => {
                if matches!(**inner, Ty::Slice(_)) || matches!(&**inner, Ty::Prim(p) if p == "str") {
                    return Err(
                        "is a borrowed string or slice, which has no single C value; return a `String` or a handle"
                            .to_string(),
                    );
                }
                let (rust, carrot) =
                    self.element(inner, api, by_id).or_else(|| self.pointee(inner)).ok_or_else(|| unsupported(ty))?;
                let pointer = if *mutable { "*mut" } else { "*const" };
                out.returns(&format!("{pointer} {rust}"), &format!("CPtr<{carrot}>"));
                out.body.push(format!("({call}) as {pointer} {rust}"));
            }
            Ty::Path { .. } if ty.tail() == Some("String") && self.is_external(ty) => {
                *string_result = true;
                out.returns("*mut ::core::ffi::c_char", "CPtr<CChar>");
                out.body.push(format!(
                    "::std::ffi::CString::new({call}).expect(\"a returned string must not contain NUL\").into_raw()"
                ));
            }
            Ty::Path { .. } => {
                if let Some(num) = self.c_alias(ty) {
                    let carrot = if ty.tail() == Some("c_char") { "CChar".to_string() } else { num.1 };
                    out.returns(&num.0, &carrot);
                    out.body.push(call.to_string());
                    return Ok(());
                }
                let Ty::Path { id: Some(id), .. } = ty else { return Err(unsupported(ty)) };
                let def = &api.types[*by_id.get(id).ok_or_else(|| unsupported(ty))?];
                match &def.class {
                    Class::Handle => {
                        out.returns(&format!("*mut {}", def.rust_path), &format!("CPtr<{}>", def.name));
                        out.body.push(format!("::std::boxed::Box::into_raw(::std::boxed::Box::new({call}))"));
                    }
                    Class::Value { .. } => {
                        let name = unique_name("result", &out.names);
                        out.param(&name, &format!("*mut {}", def.rust_path), &format!("CPtr<{}>", def.name));
                        out.body.push(format!("let value = {call};"));
                        out.body.push(format!("assert!(!{name}.is_null(), \"`{name}` must not be null\");"));
                        out.body.push(format!("unsafe {{ {name}.write(value) }};"));
                    }
                    Class::Enum { int, variants, repr_layout: false, .. } => {
                        out.returns(int.name(), int.name());
                        let arms = variants
                            .iter()
                            .map(|(v, n)| format!("{}::{v} => {n},", def.rust_path))
                            .collect::<Vec<_>>()
                            .join(" ");
                        out.body.push(format!("#[allow(unreachable_patterns)] match {call} {{ {arms} _ => panic!(\"unrecognized Rust enum variant\"), }}"));
                    }
                    Class::Enum { int, .. } => {
                        out.returns(int.name(), int.name());
                        out.body.push(format!("{call} as {}", int.name()));
                    }
                }
            }
            _ => return Err(unsupported(ty)),
        }
        Ok(())
    }
}

enum AsyncOutput<'a> {
    Plain(Option<&'a Ty>),
    Option(&'a Ty),
    Result(&'a Ty),
}

impl<'a> AsyncOutput<'a> {
    fn value(&self) -> Option<&'a Ty> {
        match self {
            Self::Plain(value) => *value,
            Self::Option(value) | Self::Result(value) => Some(value),
        }
    }
}

/// The two signatures and the code between them, built parameter by parameter.
#[derive(Default)]
pub struct Lowering {
    names: Vec<String>,
    shim: Vec<(String, String)>,
    carrot: Vec<(String, String)>,
    prelude: Vec<String>,
    args: Vec<String>,
    writeback: Vec<String>,
    shim_ret: Option<String>,
    carrot_ret: Option<String>,
    body: Vec<String>,
}

impl Lowering {
    fn param(&mut self, name: &str, shim: &str, carrot: &str) {
        self.shim.push((name.to_string(), shim.to_string()));
        self.carrot.push((carrot_name(name), carrot.to_string()));
    }

    fn returns(&mut self, shim: &str, carrot: &str) {
        self.shim_ret = Some(shim.to_string());
        self.carrot_ret = Some(carrot.to_string());
    }
}

fn unique_name(base: &str, taken: &[String]) -> String {
    let mut name = base.to_string();
    while taken.iter().any(|t| t == &name) {
        name.push('_');
    }
    name
}

/// A parameter's name: the Rust name when it is an identifier, `argN` when it is a pattern, and never a name that
/// Carrot reserves or that an earlier parameter already took.
fn param_name(name: &str, index: usize, taken: &[String]) -> String {
    let base = if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && name != "_" && !name.is_empty() {
        carrot_name(name)
    } else {
        format!("arg{index}")
    };
    unique_name(&base, taken)
}

fn substitute_self(ty: &Ty, self_ty: Option<&Ty>) -> Ty {
    let Some(replacement) = self_ty else { return ty.clone() };
    match ty {
        Ty::Generic(name) if name == "Self" => replacement.clone(),
        Ty::Ref { mutable, inner } => Ty::Ref { mutable: *mutable, inner: Box::new(substitute_self(inner, self_ty)) },
        Ty::Ptr { mutable, inner } => Ty::Ptr { mutable: *mutable, inner: Box::new(substitute_self(inner, self_ty)) },
        Ty::Slice(inner) => Ty::Slice(Box::new(substitute_self(inner, self_ty))),
        Ty::Array(inner, len) => Ty::Array(Box::new(substitute_self(inner, self_ty)), len.clone()),
        Ty::Path { path, id, args } => {
            Ty::Path { path: path.clone(), id: *id, args: args.iter().map(|t| substitute_self(t, self_ty)).collect() }
        }
        Ty::Tuple(es) => Ty::Tuple(es.iter().map(|t| substitute_self(t, self_ty)).collect()),
        other => other.clone(),
    }
}

fn strip_suffix(text: &str, ty: &str) -> String {
    text.strip_suffix(ty).unwrap_or(text).to_string()
}

/// The text of a Rust string literal with the escapes that mean the same in Carrot; `None` for the rest.
fn rust_string_literal(expr: &str) -> Option<String> {
    let inner = expr.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            '\'' => out.push('\''),
            _ => return None,
        }
    }
    Some(out)
}

/// A Carrot string literal: braces are doubled because `{` starts an interpolation.
pub fn carrot_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '{' => out.push_str("{{"),
            '}' => out.push_str("}}"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_snake_case() {
        assert_eq!(snake("Counter"), "counter");
        assert_eq!(snake("Vec2"), "vec2");
        assert_eq!(snake("HTTPServer"), "http_server");
        assert_eq!(snake("into_total"), "into_total");
        assert_eq!(snake("Rect"), "rect");
    }

    #[test]
    fn a_reserved_word_gains_an_underscore() {
        assert_eq!(carrot_name("type"), "type_");
        assert_eq!(carrot_name("len"), "len");
    }

    #[test]
    fn string_literals_keep_their_meaning() {
        assert_eq!(rust_string_literal("\"a\\nb\"").as_deref(), Some("a\nb"));
        assert_eq!(rust_string_literal("\"\\u{41}\""), None);
        assert_eq!(carrot_string("a{b}\"c"), "\"a{{b}}\\\"c\"");
    }

    #[test]
    fn parameter_names_are_unique_identifiers() {
        assert_eq!(param_name("type", 0, &[]), "type_");
        assert_eq!(param_name("(a, b)", 2, &[]), "arg2");
        assert_eq!(param_name("x", 1, &["x".to_string()]), "x_");
    }

    #[test]
    fn the_pointer_width_comes_from_the_triple() {
        assert_eq!(pointer_bytes("x86_64-unknown-linux-gnu"), Ok(8));
        assert_eq!(pointer_bytes("i686-pc-windows-msvc"), Ok(4));
        assert!(pointer_bytes("mystery-none").is_err());
    }
}
