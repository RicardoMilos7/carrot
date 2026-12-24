//! Per-concrete-type exports; use fully qualified calls so colliding trait method names remain unambiguous.
use super::*;
use crate::rustdoc::ImplDef;

/// One selected method (including a default Rust implementation inherited by the concrete type).
struct Method<'a> {
    item: &'a Item,
    func: Func,
    upstream: Option<&'a Item>,
    owner: Option<(String, String)>,
}

/// Substitute explicitly defined associated types in the impl or inherited default signature.
fn instantiate(ty: &mut Ty, assoc: &HashMap<String, Ty>) {
    match ty {
        Ty::Generic(key) => {
            if let Some(value) = assoc.get(key) {
                *ty = value.clone();
            }
        }
        Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } | Ty::Array(inner, _) | Ty::Slice(inner) => {
            instantiate(inner, assoc)
        }
        Ty::Path { args, .. } | Ty::Tuple(args) => {
            for v in args {
                instantiate(v, assoc)
            }
        }
        _ => {}
    }
}

impl<'a> Builder<'a> {
    /// The projected signatures used both to discover instantiated result/argument types and to emit the
    /// methods. A concrete `type State = ...` in the impl also applies to the trait's inherited defaults.
    pub(super) fn projected_trait_functions(
        &self,
        block: &ImplDef,
        trait_id: u32,
    ) -> Vec<(&'a Item, Func, Option<&'a Item>)> {
        let methods: BTreeMap<_, _> = match self.krate.item(trait_id).map(|i| &i.kind) {
            Some(Kind::Trait { items }) => items
                .iter()
                .filter_map(|&id| self.krate.item(id))
                .filter_map(|i| i.name.as_ref().map(|n| (n.as_str(), i)))
                .collect(),
            _ => BTreeMap::new(),
        };
        let assoc: HashMap<_, _> = block
            .items
            .iter()
            .filter_map(|&id| self.krate.item(id))
            .filter_map(|v| {
                let Kind::Associated(Some(ty)) = &v.kind else { return None };
                Some((format!("<Self as #{trait_id}>::{}", v.name.as_ref()?), ty.clone()))
            })
            .collect();
        block
            .items
            .iter()
            .filter_map(|&id| self.krate.item(id))
            .chain(block.provided.iter().filter_map(|n| methods.get(n.as_str()).copied()))
            .filter_map(|item| {
                let (Kind::Function(func), Some(name)) = (&item.kind, &item.name) else { return None };
                let mut func = func.clone();
                for (_, p) in &mut func.inputs {
                    instantiate(p, &assoc);
                }
                if let Some(o) = &mut func.output {
                    instantiate(o, &assoc);
                }
                Some((item, func, methods.get(name.as_str()).copied()))
            })
            .collect()
    }

    fn omitted_trait(&mut self, ty: &str, imp: &ImplDef, reason: &str) {
        let tr = imp.trait_name.as_deref().unwrap_or("?");
        for &id in &imp.items {
            if let Some(item) = self.krate.item(id)
                && let (Some(method), Kind::Function(_)) = (&item.name, &item.kind)
            {
                self.skipped(item, &format!("the trait method `<{ty} as {tr}>::{method}`"), reason);
            }
        }
        for method in &imp.provided {
            self.notes.push(format!("the provided trait method `<{ty} as {tr}>::{method}` was skipped: {reason}"));
        }
    }

    pub(super) fn methods(&mut self, api: &mut Api, prefix: &str, index: usize, by_id: &HashMap<u32, usize>) {
        let id = api.types[index].id;
        let Some(item) = self.krate.item(id) else { return };
        let (Kind::Struct { impls, .. } | Kind::Enum { impls, .. }) = &item.kind else { return };
        let ty = &api.types[index];
        let type_name = ty.name.clone();
        let type_path = ty.rust_path.clone();
        let self_ty = Ty::Path { path: type_name.clone(), id: Some(id), args: Vec::new() };
        let mut selected = Vec::new();
        let mut blanket = std::collections::BTreeSet::new();
        for &impl_id in impls {
            let Some(Kind::Impl(block)) = self.krate.item(impl_id).map(|i| &i.kind) else { continue };
            if !block.associated {
                // Inherited blanket impls are often dozens of unrelated generic methods per type. List the
                // actual names together rather than silently dropping them or issuing a warning for every one.
                if let Some(tr) = &block.trait_name {
                    let direct = block
                        .items
                        .iter()
                        .filter_map(|&id| self.krate.item(id))
                        .filter(|i| matches!(i.kind, Kind::Function(_)))
                        .filter_map(|i| i.name.as_ref());
                    for name in direct.chain(&block.provided) {
                        blanket.insert(format!("{tr}::{name}"));
                    }
                }
                continue;
            }
            if block.for_id != Some(id) {
                continue;
            }
            if block.inherent {
                if block.generic {
                    continue;
                }
                for item in block.items.iter().filter_map(|&id| self.krate.item(id)) {
                    if let Kind::Function(func) = &item.kind
                        && item.public
                        && item.name.is_some()
                    {
                        selected.push(Method { item, func: func.clone(), upstream: None, owner: None });
                    }
                }
                continue;
            }
            if !block.positive_concrete || block.generic || block.drop_trait {
                self.omitted_trait(
                    &type_name,
                    block,
                    "this trait implementation cannot be called through a concrete C signature",
                );
                continue;
            }
            let Some(trait_id) = block.trait_id else { continue };
            let known = self.krate.external_traits.get(&trait_id).and_then(|path| known_standard_trait(path));
            let (tr_path, stable_methods) = match (self.trait_paths.get(&trait_id), known) {
                (Some(path), _) => (path.clone(), None),
                (None, Some((path, names))) => (path.to_owned(), Some(names)),
                _ => {
                    self.omitted_trait(
                        &type_name,
                        block,
                        "the trait has no directly accessible public path in the bound crate",
                    );
                    continue;
                }
            };
            let owner = Some((tr_path.clone(), tr_path.split("::").skip(2).map(snake).collect::<Vec<_>>().join("_")));
            let projected = self.projected_trait_functions(block, trait_id);
            for name in &block.provided {
                if !projected.iter().any(|(item, _, _)| item.name.as_deref() == Some(name.as_str())) {
                    self.notes.push(format!("the provided trait method `<{type_name} as {tr_path}>::{name}` was skipped: its signature is not present in the bound crate's rustdoc JSON"));
                }
            }
            for (item, func, upstream) in projected {
                let Some(name) = &item.name else { continue };
                if stable_methods.is_some_and(|known| !known.contains(&name.as_str())) {
                    self.skipped(
                        item,
                        &format!("the trait method `<{type_name} as {tr_path}>::{name}`"),
                        "it is not a supported stable standard-library method",
                    );
                    continue;
                }
                selected.push(Method { item, func, upstream, owner: owner.clone() });
            }
        }
        if !blanket.is_empty() {
            self.notes.push(format!(
                "blanket or synthetic trait methods on `{type_name}` were skipped: {}",
                blanket.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        // Give unique trait methods a short name and qualify every conflicting trait. Inherent methods keep their names.
        let mut counts = HashMap::new();
        for method in &selected {
            *counts.entry(method.item.name.as_deref().unwrap()).or_insert(0) += 1;
        }
        for method in selected {
            let name = method.item.name.as_deref().unwrap();
            let mut symbol = format!("{prefix}_{}_{name}", snake(&type_name));
            let (path, label) = match &method.owner {
                Some((tr, qualifier)) => {
                    if counts[name] > 1 {
                        symbol = format!("{prefix}_{}_{qualifier}_{name}", snake(&type_name));
                    }
                    (format!("<{type_path} as {tr}>::{name}"), format!("<{type_name} as {tr}>::{name}"))
                }
                None => (format!("{type_path}::{name}"), format!("{type_name}::{name}")),
            };
            // Keep the implementation span for navigation; a missing impl comment inherits its trait contract.
            let definition = Item {
                id: method.item.id,
                name: method.item.name.clone(),
                public: method.item.public,
                attrs: method.item.attrs.clone(),
                docs: method.item.docs.clone().or_else(|| method.upstream.and_then(|m| m.docs.clone())),
                file: method.item.file.clone(),
                line: method.item.line,
                column: method.item.column,
                kind: Kind::Function(method.func.clone()),
            };
            self.function_at(api, &definition, &method.func, &symbol, &label, Some(&self_ty), &path, by_id);
            if matches!(method.func.inputs.first(),Some((name,Ty::Ref{mutable:false,inner})) if name=="self" && matches!(inner.as_ref(),Ty::Generic(g) if g=="Self"))
            {
                self.shared_receivers.insert(symbol);
            }
        }
        // Display/Debug's Rust fmt(&self, &mut Formatter) signature is not a
        // standalone ABI value. Project the useful format operation instead, using
        // a real concrete standard-library impl as proof, not a similarly named trait.
        for &impl_id in impls {
            let Some(impl_item) = self.krate.item(impl_id) else { continue };
            let Kind::Impl(block) = &impl_item.kind else { continue };
            if !block.positive_concrete || block.generic || block.for_id != Some(id) {
                continue;
            }
            let Some(trait_path) = block.trait_id.and_then(|id| self.krate.external_traits.get(&id)) else { continue };
            let (mut name, format_spec, docs) = match trait_path.as_str() {
                "core::fmt::Display" => {
                    ("display".to_string(), "{}", "Format this value using its Rust Display implementation.")
                }
                "core::fmt::Debug" => {
                    ("debug".to_string(), "{:?}", "Format this value using its Rust Debug implementation.")
                }
                _ => continue,
            };
            let mut symbol = format!("{prefix}_{}_{name}", snake(&type_name));
            if counts.contains_key(name.as_str()) || self.names.contains(&symbol) {
                name.push_str("_rust");
                symbol = format!("{prefix}_{}_{name}", snake(&type_name));
            }
            if counts.contains_key(name.as_str()) || self.names.contains(&symbol) {
                continue;
            }
            let upstream = block
                .items
                .iter()
                .filter_map(|&id| self.krate.item(id))
                .find(|it| it.name.as_deref() == Some("fmt"))
                .unwrap_or(impl_item);
            let func = Func {
                inputs: vec![("self".into(), Ty::Ref { mutable: false, inner: Box::new(Ty::Generic("Self".into())) })],
                output: Some(Ty::Path { path: "::std::string::String".into(), id: None, args: Vec::new() }),
                ..Func::default()
            };
            let definition = Item {
                id: upstream.id,
                name: Some(name.clone()),
                public: true,
                attrs: Default::default(),
                docs: Some(docs.into()),
                file: upstream.file.clone(),
                line: upstream.line,
                column: upstream.column,
                kind: Kind::Function(func.clone()),
            };
            let path = format!("(|carrot_value: &{type_path}| ::std::format!(\"{format_spec}\", carrot_value))");
            self.function_at(api, &definition, &func, &symbol, &name, Some(&self_ty), &path, by_id);
            self.shared_receivers.insert(symbol);
        }
    }

    /// Data-carrying enums remain boxed; expose variant construction, not a fictional C-compatible Rust union.
    pub(super) fn variant_constructors(
        &mut self,
        api: &mut Api,
        prefix: &str,
        index: usize,
        by_id: &HashMap<u32, usize>,
    ) {
        let def = &api.types[index];
        if !matches!(def.class, Class::Handle) {
            return;
        }
        // Instantiated generic enums have a synthetic type ID; their variant definitions still
        // live under the original enum's ID. Use the same proved substitutions as its methods.
        let concrete = self.concrete_handles.iter().find(|h| h.synthetic == def.id);
        let source_id = concrete.map_or(def.id, |h| h.original);
        let Some(Kind::Enum { variants, params, .. }) = self.krate.item(source_id).map(|i| &i.kind) else { return };
        let subst = if let Some(h) = concrete {
            let patterns = params
                .iter()
                .filter_map(|p| match p {
                    GenericParam::Type(n) => Some(Ty::Generic(n.clone())),
                    GenericParam::Const(_) => None,
                })
                .collect::<Vec<_>>();
            let Some(mut subst) = Substitution::match_impl(&patterns, &h.args) else { return };
            subst.resolve_associated(self.krate);
            Some(subst)
        } else {
            None
        };
        let type_name = def.name.clone();
        let rust_path = if concrete.is_some() { def.rust_path.replacen("<", "::<", 1) } else { def.rust_path.clone() };
        let generic = concrete.is_some();
        let ty = Ty::Path { path: def.rust_path.clone(), id: Some(def.id), args: vec![] };
        for id in variants {
            let Some(item) = self.krate.item(*id) else { continue };
            let (Kind::Variant { plain, named, fields, .. }, Some(name)) = (&item.kind, &item.name) else { continue };
            let label = format!("{type_name}::{name}");
            let what = format!("the enum variant `{label}`");
            let Some(fields) = fields.as_ref().filter(|_| !item.attrs.non_exhaustive) else {
                self.skipped(item, &what, "its fields are private or non-exhaustive");
                continue;
            };
            let inputs = fields
                .iter()
                .enumerate()
                .map(|(i, &id)| {
                    let field = self.krate.item(id)?;
                    let Kind::Field(ty) = &field.kind else { return None };
                    Some((
                        if *named { field.name.clone()? } else { format!("arg{i}") },
                        subst.as_ref().map_or_else(|| ty.clone(), |s| s.apply(ty)),
                    ))
                })
                .collect::<Option<Vec<_>>>();
            let Some(inputs) = inputs else {
                self.skipped(item, &what, "its field types cannot be read from rustdoc");
                continue;
            };
            let variant = format!("{rust_path}::{name}");
            let path = if *plain {
                format!("(|| {variant})")
            } else if *named {
                let args = (0..inputs.len()).map(|i| format!("arg{i}")).collect::<Vec<_>>().join(", ");
                let fields = inputs
                    .iter()
                    .enumerate()
                    .map(|(i, (n, _))| format!("r#{n}: arg{i}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("(|{args}| {variant} {{ {fields} }})")
            } else {
                variant
            };
            let func = Func {
                inputs,
                output: Some(ty.clone()),
                static_result: false,
                variadic: false,
                generic: false,
                params: vec![],
                known_input_bounds: vec![],
                is_async: false,
                is_unsafe: false,
                abi_c: false,
            };
            // Generic sum types commonly have consuming methods with the same spelling as
            // their variants (e.g. Either::left). Preserve both APIs without a raw collision.
            let symbol = format!(
                "{prefix}_{}_{kind}{}",
                snake(&type_name),
                snake(name),
                kind = if generic { "variant_" } else { "" },
            );
            self.function_at(api, item, &func, &symbol, &label, Some(&ty), &path, by_id);
        }
    }
}

impl Builder<'_> {
    /// A static handle is *not* usable by arbitrary owned-handle functions. Generate distinct raw entries only for
    /// shared receiver calls, delegating to the original shim after checking its actual pointer signature.
    pub(super) fn static_methods(&mut self, api: &mut Api, prefix: &str) {
        let mut wrappers = Vec::new();
        let mut origins = Vec::new();
        for (base, stat) in &api.static_handles {
            let stem = format!("{prefix}_{}_", snake(base));
            let original = format!("CPtr<{base}>");
            let static_ptr = format!("CPtr<{stat}>");
            for w in &api.wrappers {
                let Some(method) = w.symbol.strip_prefix(&stem) else { continue };
                if !self.shared_receivers.contains(&w.symbol) {
                    continue;
                }
                if !matches!(w.carrot_params.first(), Some((n,ty)) if n=="this" && ty==&original)
                    || !matches!(w.shim_params.first(), Some((_,ty)) if ty.starts_with("*const "))
                {
                    continue;
                }
                let symbol = format!("{stem}static_{method}");
                if !self.names.insert(symbol.clone()) {
                    self.notes.push(format!("static method `{symbol}` conflicts with an existing binding"));
                    continue;
                }
                let mut carrot_params = w.carrot_params.clone();
                carrot_params[0].1 = static_ptr.clone();
                let args = w.shim_params.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
                wrappers.push(Wrapper {
                    symbol: symbol.clone(),
                    docs: w.docs.clone(),
                    carrot_params,
                    carrot_ret: w.carrot_ret.clone(),
                    shim_params: w.shim_params.clone(),
                    shim_ret: w.shim_ret.clone(),
                    body: vec![format!("{}({args})", w.symbol)],
                });
                if let Some((_, loc)) = api.origins.iter().find(|(n, _)| n == &w.symbol) {
                    origins.push((
                        symbol,
                        crate::rustdoc::SourceLocation { file: loc.file.clone(), line: loc.line, column: loc.column },
                    ));
                }
            }
        }
        api.wrappers.extend(wrappers);
        api.origins.extend(origins);
    }
}

/// Only stable, public prelude paths and their stable methods. Rustdoc may place hidden and unstable
/// methods in derived impls too; looking up by the external trait identity avoids treating a user
/// trait named Clone as core::clone::Clone.
fn known_standard_trait(identity: &str) -> Option<(&'static str, &'static [&'static str])> {
    Some(match identity {
        "core::clone::Clone" => ("::core::clone::Clone", &["clone", "clone_from"]),
        "core::default::Default" => ("::core::default::Default", &["default"]),
        "core::cmp::PartialEq" => ("::core::cmp::PartialEq", &["eq", "ne"]),
        "alloc::string::ToString" => ("::std::string::ToString", &["to_string"]),
        "core::str::traits::FromStr" => ("::core::str::FromStr", &["from_str"]),
        _ => return None,
    })
}
