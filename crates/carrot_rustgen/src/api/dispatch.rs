//! A Rust trait object never crosses the ABI. For a finite set of public local implementors,
//! generate typed pointer parameters and let rustc perform the coercion at the call itself.
use super::{Api, Builder, Class, Func, Item, Kind, Ty, snake};
use std::collections::HashMap;

/// Upper bound on wrapper combinations for signatures accepting multiple dynamic arguments.
const MAX_ALTERNATIVES: usize = 64;

impl Builder<'_> {
    /// A generic AsRef<[u8]> or AsRef<str> input can use the standard library's
    /// known borrowed slice/string implementor. Every such parameter must occur
    /// directly in the argument list, never embedded in an opaque generic type
    /// or the returned shape. Let Rust infer the monomorphization from the call.
    pub(super) fn as_ref_specialization(&self, func: &Func) -> Option<Func> {
        use crate::rustdoc::GenericParam;

        if func.as_ref_inputs.is_empty() || func.as_ref_inputs.len() != func.params.len() {
            return None;
        }
        let mut concrete = func.clone();
        let mut substitutions = HashMap::new();
        for (name, id, ty) in &func.as_ref_inputs {
            if self.krate.external_traits.get(id).map(String::as_str) != Some("core::convert::AsRef")
                || !func.params.iter().any(|p| matches!(p, GenericParam::Type(n) if n == name))
            {
                return None;
            }
            substitutions.insert(name.as_str(), Ty::Ref { mutable: false, inner: Box::new(ty.clone()) });
        }
        fn mentions(ty: &Ty, params: &HashMap<&str, Ty>) -> bool {
            match ty {
                Ty::Generic(name) => params.contains_key(name.as_str()),
                Ty::Path { args, .. } | Ty::Tuple(args) => args.iter().any(|a| mentions(a, params)),
                Ty::Ref { inner, .. } | Ty::Ptr { inner, .. } | Ty::Slice(inner) | Ty::Array(inner, _) => {
                    mentions(inner, params)
                }
                _ => false,
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        for (_, ty) in &mut concrete.inputs {
            if let Ty::Generic(name) = ty
                && let Some(replacement) = substitutions.get(name.as_str())
            {
                seen.insert(name.clone());
                *ty = replacement.clone();
            } else if mentions(ty, &substitutions) {
                return None;
            }
        }
        if seen.len() != substitutions.len() || concrete.output.as_ref().is_some_and(|ty| mentions(ty, &substitutions))
        {
            return None;
        }
        concrete.generic = false;
        concrete.as_ref_inputs.clear();
        Some(concrete)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn expand_dyn(
        &mut self,
        api: &mut Api,
        item: &Item,
        func: &Func,
        symbol: &str,
        label: &str,
        self_ty: Option<&Ty>,
        rust_path: &str,
        ids: &HashMap<u32, usize>,
    ) -> bool {
        let dynamic: Vec<_> = func
            .inputs
            .iter()
            .enumerate()
            .filter_map(|(i, (_, t))| {
                let Ty::Ref { mutable, inner } = t else { return None };
                let Ty::Dyn { id, name } = inner.as_ref() else { return None };
                Some((i, *mutable, *id, name.as_str()))
            })
            .collect();
        if dynamic.is_empty() {
            return false;
        }
        let mut variants = vec![(func.clone(), symbol.to_owned())];
        for (index, mutable, trait_id, trait_name) in dynamic {
            let mut candidates: Vec<_> = api.types.iter().filter(|ty| {
                // Methods via a mutable enum tag could not propagate receiver mutation, so never synthesize such a call.
                if !matches!(ty.class, Class::Handle|Class::Value { .. }) { return false; }
                let Some(Kind::Struct { impls, .. } | Kind::Enum { impls, .. }) = self.krate.item(ty.id).map(|i| &i.kind) else { return false };
                impls.iter().any(|id| matches!(self.krate.item(*id).map(|it| &it.kind),
                    Some(Kind::Impl(b)) if b.positive_concrete && !b.generic && b.for_id == Some(ty.id) && b.trait_id == Some(trait_id)))
            }).map(|ty| (ty.id, ty.name.clone(), ty.rust_path.clone())).collect();
            candidates.sort_by(|a, b| a.1.cmp(&b.1));
            if candidates.is_empty() || variants.len().saturating_mul(candidates.len()) > MAX_ALTERNATIVES {
                self.skipped(item,&format!("the function `{label}`"),&format!(
                    "dynamic trait `{trait_name}` has no eligible local implementor or exceeds the {MAX_ALTERNATIVES}-combination dispatch limit"));
                return true;
            }
            variants = variants
                .into_iter()
                .flat_map(|(func, sym)| {
                    candidates.iter().map(move |(id, name, path)| {
                        let mut f = func.clone();
                        f.inputs[index].1 = Ty::Ref {
                            mutable,
                            inner: Box::new(Ty::Path { path: path.clone(), id: Some(*id), args: vec![] }),
                        };
                        (f, format!("{sym}_with_{}", snake(name)))
                    })
                })
                .collect();
        }
        for (variant, export) in variants {
            self.function_at(api, item, &variant, &export, label, self_ty, rust_path, ids);
            // Static receiver projection must see this concrete export, not just its unspecialized base name.
            if self_ty.is_some()
                && matches!(variant.inputs.first(),Some((name,Ty::Ref{mutable:false,inner})) if name=="self" && matches!(inner.as_ref(),Ty::Generic(g) if g=="Self"))
            {
                self.shared_receivers.insert(export);
            }
        }
        true
    }
}
