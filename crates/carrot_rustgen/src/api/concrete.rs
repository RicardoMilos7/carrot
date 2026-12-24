//! Infer only the finite concrete local Rust types that actually occur in public, monomorphic signatures.
//! Never invent substitutions or guess whether a type satisfies a trait bound.
use super::{Api, Builder, Found, Func, is_carrot_ident, snake};
use crate::rustdoc::{GenericParam, Kind, StructKind, Ty};
use crate::specialize::{Argument, Instantiation, Substitution, same_type};
use std::collections::{BTreeMap, BTreeSet, HashMap};

impl Builder<'_> {
    pub(super) fn infer_concrete_handles(
        &mut self,
        found: &[Found],
        api: &mut Api,
        by_id: &mut HashMap<u32, usize>,
    ) -> Vec<Instantiation> {
        let entries: HashMap<u32, &Found> = found.iter().map(|f| (f.id, f)).collect();
        let mut candidates = BTreeMap::new();
        for entry in found {
            let item = self.krate.item(entry.id).expect("a public item was indexed");
            let mut signatures = Vec::new();
            match &item.kind {
                Kind::Function(f) => signatures.push(f.clone()),
                Kind::Struct { impls, generic: false, .. } | Kind::Enum { impls, generic: false, .. } => {
                    for id in impls {
                        let Some(Kind::Impl(block)) = self.krate.item(*id).map(|i| &i.kind) else { continue };
                        if !block.inherent
                            && block.positive_concrete
                            && !block.generic
                            && block.for_id == Some(entry.id)
                            && let Some(tr) = block.trait_id.filter(|id| self.trait_paths.contains_key(id))
                        {
                            signatures.extend(self.projected_trait_functions(block, tr).into_iter().map(|(_, f, _)| f));
                        }
                        if !block.inherent || block.generic || block.for_id != Some(entry.id) {
                            continue;
                        }
                        for method in &block.items {
                            let Some(it) = self.krate.item(*method) else { continue };
                            if it.public
                                && let Kind::Function(f) = &it.kind
                            {
                                signatures.push(f.clone());
                            }
                        }
                    }
                }
                _ => {}
            }
            for f in signatures.into_iter().filter(|f| !f.generic && !f.is_async && !f.variadic) {
                for ty in f.inputs.iter().map(|(_, t)| t).chain(f.output.iter()) {
                    self.find_instances(ty, &entries, &mut candidates);
                }
            }
        }
        let mut inferred = Vec::new();
        for (_, (id, args, arg_names, stem)) in candidates {
            if self.concrete_handles.iter().any(|h| {
                h.original == id && h.args.len() == args.len() && h.args.iter().zip(&args).all(|(a, b)| same_type(a, b))
            }) {
                continue;
            }
            let alias = (0u32..)
                .map(|i| if i == 0 { stem.clone() } else { format!("{stem}{}", i + 1) })
                .find(|name| !self.names.contains(name) && super::names::available(&self.type_families, name))
                .expect("finite public namespace");
            let mut spec = Instantiation {
                alias,
                item: path(entries[&id]),
                args: arg_names.into_iter().map(Argument::Type).collect(),
                methods: Some(vec![]),
            };
            if let Err(why) = self.add_concrete_handle(api, found, by_id, &spec) {
                self.notes.push(format!("inferred Rust type `{}` was skipped: {why}", spec.item));
                continue;
            }
            // Only project methods whose impl can be selected structurally: a conditional impl may not
            // apply to this concrete type. A manifest request can explicitly ask rustc to check its bounds.
            let (_, impls) = match &self.krate.item(id).unwrap().kind {
                Kind::Struct { params, impls, .. } | Kind::Enum { params, impls, .. } => (params, impls),
                _ => unreachable!(),
            };
            let mut methods = BTreeSet::new();
            for id in impls {
                let Some(Kind::Impl(block)) = self.krate.item(*id).map(|i| &i.kind) else { continue };
                if !block.inherent || !block.unconditional {
                    continue;
                }
                let Ty::Path { args: pattern, .. } = &block.target else { continue };
                if Substitution::match_impl(pattern, &args).is_none() {
                    continue;
                }
                for id in &block.items {
                    let Some(it) = self.krate.item(*id) else { continue };
                    if it.public
                        && let Kind::Function(f) = &it.kind
                        && !f.generic
                        && !f.is_async
                        && !f.variadic
                        && let Some(n) = &it.name
                    {
                        methods.insert(n.clone());
                    }
                }
            }
            spec.methods = Some(methods.into_iter().collect());
            inferred.push(spec);
        }
        inferred
    }

    /// For inferred plain data records, expose field extraction rather than copying an unknown Rust value.
    /// The checked receiver is moved; Rust still drops every other field exactly once. Never move a field
    /// out of a type implementing Drop or try to construct a non-exhaustive/private layout.
    pub(super) fn concrete_fields(
        &mut self,
        api: &mut Api,
        prefix: &str,
        ids: &HashMap<u32, usize>,
        spec: &Instantiation,
    ) {
        let Some(h) = self.concrete_handles.iter().find(|h| h.key == spec.alias) else { return };
        let Some(item) = self.krate.item(h.original) else { return };
        let Kind::Struct { kind: StructKind::Plain { fields, stripped }, impls, params, .. } = &item.kind else {
            return;
        };
        if self.has_drop(impls) {
            return;
        }
        let pat = params
            .iter()
            .filter_map(|p| match p {
                GenericParam::Type(n) => Some(Ty::Generic(n.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(subst) = Substitution::match_impl(&pat, &h.args) else { return };
        let def = &api.types[ids[&h.synthetic]];
        let rust = def.rust_path.clone();
        let alias = def.name.clone();
        let ty = Ty::Path { path: rust.clone(), id: Some(h.synthetic), args: vec![] };
        let mut inputs = Vec::new();
        for id in fields {
            let Some(f) = self.krate.item(*id) else { continue };
            let (true, Some(name), Kind::Field(t)) = (f.public, &f.name, &f.kind) else { continue };
            let field = subst.apply(t);
            let take = format!("{prefix}_{}_into_{}", snake(&alias), snake(name));
            let consume =
                Func { inputs: vec![("self".into(), ty.clone())], output: Some(field.clone()), ..Default::default() };
            self.function_at(
                api,
                f,
                &consume,
                &take,
                &format!("{alias}::into_{name}"),
                Some(&ty),
                &format!("(|v: {rust}| v.r#{name})"),
                ids,
            );
            inputs.push((name.clone(), field));
        }
        if *stripped || item.attrs.non_exhaustive || inputs.len() != fields.len() || fields.is_empty() {
            return;
        }
        let args = (0..inputs.len()).map(|i| format!("p{i}")).collect::<Vec<_>>();
        let pairs = inputs.iter().zip(&args).map(|((n, _), v)| format!("r#{n}: {v}")).collect::<Vec<_>>().join(", ");
        // A struct expression in Rust's value namespace uses a turbofish for its generic arguments.
        let construct = rust.replacen('<', "::<", 1);
        let closure = format!("(|{}| {construct} {{ {pairs} }})", args.join(", "));
        let symbol = format!("{prefix}_{}_from_fields", snake(&alias));
        let func = Func { inputs, output: Some(ty.clone()), ..Default::default() };
        self.function_at(api, item, &func, &symbol, &format!("{alias}::from_fields"), Some(&ty), &closure, ids);
    }

    fn find_instances(&self, ty: &Ty, entries: &HashMap<u32, &Found>, out: &mut Candidates) {
        match ty {
            Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } | Ty::Array(inner, _) | Ty::Slice(inner) => {
                self.find_instances(inner, entries, out)
            }
            Ty::Tuple(items) => {
                for item in items {
                    self.find_instances(item, entries, out);
                }
            }
            Ty::Path { id, args, .. } => {
                for arg in args {
                    self.find_instances(arg, entries, out);
                }
                let Some(id) = *id else { return };
                let Some(entry) = entries.get(&id) else { return };
                let Some(
                    Kind::Struct { generic: true, borrowed: false, params, .. }
                    | Kind::Enum { generic: true, borrowed: false, params, .. },
                ) = self.krate.item(id).map(|it| &it.kind)
                else {
                    return;
                };
                if params.len() != args.len()
                    || args.is_empty()
                    || params.iter().any(|p| !matches!(p, GenericParam::Type(_)))
                {
                    return;
                }
                let mut names = vec![];
                let mut stem = self.type_names[&id].clone();
                for arg in args {
                    let (name, suffix) = match arg {
                        Ty::Prim(p) if self.prim_layout(p).is_some() => (p.clone(), pascal(p)),
                        Ty::Tuple(v) if v.is_empty() => ("()".into(), "Unit".into()),
                        Ty::Path { args, id, .. } if args.is_empty() => {
                            if arg.tail() == Some("String") && self.is_external(arg) {
                                ("String".into(), "String".into())
                            } else if let Some(id) = id
                                && let Some(entry) = entries.get(id)
                                && let Some(name) = self.type_names.get(id)
                                && matches!(
                                    self.krate.item(*id).map(|i| &i.kind),
                                    Some(
                                        Kind::Struct { generic: false, borrowed: false, .. }
                                            | Kind::Enum { generic: false, borrowed: false, .. }
                                    )
                                )
                            {
                                (path(entry), name.clone())
                            } else {
                                return;
                            }
                        }
                        _ => return,
                    };
                    names.push(name);
                    stem.push_str(&suffix);
                }
                if !is_carrot_ident(&stem) {
                    return;
                }
                out.entry((path(entry), names.clone())).or_insert((id, args.clone(), names, stem));
            }
            _ => {}
        }
    }
}

type Candidates = BTreeMap<(String, Vec<String>), (u32, Vec<Ty>, Vec<String>, String)>;
fn path(found: &Found) -> String {
    found.path.iter().chain(std::iter::once(&found.name)).cloned().collect::<Vec<_>>().join("::")
}

fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().into_iter().flat_map(char::to_uppercase).chain(chars).collect()
}
