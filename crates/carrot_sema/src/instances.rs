//! Instances of generic types and functions: allocating the struct, enum, or function for one argument list.

use crate::generics::{Bound, Request, nowhere};
use crate::globals::Globals;
use crate::impls::MethodScope;
use crate::resolve::ty_has_error;
use crate::session::{FnItem, ImplTemplate, Sema};
use carrot_diag::{Code, Diagnostics, FileId, Span};
use carrot_syntax::ast;
use carrot_tir::{self as tir, AdtRef, Ty};

/// Maximum nesting depth of type arguments on a generic instantiation (matches rustc's recursion limit of 128).
/// Catches runaway recursive generic instantiations after a small fixed number of steps instead of waiting for
/// the item-count backstop.
pub(crate) const MAX_TYPE_DEPTH: usize = 128;

/// Minimum observed type-argument nesting depth before a template's instance count is treated as expanding
/// recursion rather than a wide finite specialization set (issue #1916).
pub(crate) const EXPANDING_DEPTH_THRESHOLD: usize = 12;

/// Minimum number of distinct type-argument nesting depths observed for a single generic template before the
/// per-item expanding budget trips (issue #1916). Wide flat specialization sets stay at a few shallow depths.
pub(crate) const EXPANDING_DEPTH_LEVELS: u32 = 12;

/// Maximum instantiations allowed for a single generic template once it exhibits sustained type-depth growth
/// (issue #1916).
pub(crate) const MAX_EXPANDING_INSTANCES_PER_ITEM: usize = 64;

/// Backstop on total functions and types (instances included) to stop exponential branching at shallow depth
/// (such as `tests/check/err_instance_limit.ct`). Kept well above what a large real program needs (the precompiled
/// bundle of `std` and official packages plus `tests/driver` exceeds 50,000).
const MAX_ITEMS: usize = 200_000;

/// Kind of generic template tracked by the per-item monomorphization budget (issue #1916).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TemplateKind {
    Adt,
    Func,
    Method,
}

/// Per-template monomorphization statistics used to distinguish expanding recursion from wide finite
/// specialization sets (issue #1916).
#[derive(Default)]
pub(crate) struct TemplateBudget {
    pub(crate) name: String,
    pub(crate) count: usize,
    pub(crate) max_depth: usize,
    /// Bitmask of observed type-argument nesting depths (`0..=127`).
    pub(crate) distinct_depths: u128,
    pub(crate) first_call: Option<Span>,
    pub(crate) last_call: Option<Span>,
    pub(crate) last_root_call: Option<Span>,
}

impl<'t> Sema<'t> {
    /// Makes the struct or enum for a generic type and these arguments, and registers the methods of its impl blocks.
    pub(crate) fn allocate_adt(&mut self, template: usize, args: Vec<Ty>, diags: &mut Diagnostics) {
        let (gname, gmodule, is_enum, params, decl, adt_bounds, repr_c) = {
            let g = &self.globals.generic_adts[template];
            let repr_c = !g.is_enum && self.tpl.structs[g.decl].repr_c;
            (g.name.clone(), g.module, g.is_enum, g.params.clone(), g.decl, g.bounds.clone(), repr_c)
        };
        // A list with the default allocator is named `List<i32>`, the way it is written, not `List<i32, Global>`.
        let is_list = Some(template) == self.globals.lang_list || Some(template) == self.globals.lang_list_into_iter;
        let is_map = Some(template) == self.globals.lang_map || Some(template) == self.globals.lang_map_into_iter;
        let shown = match (&args[..], &self.globals.global_alloc_ty) {
            ([elem, alloc], Some(global)) if is_list && alloc == global => std::slice::from_ref(elem),
            ([_, _, alloc], Some(global)) if is_map && alloc == global => &args[..2],
            _ => &args[..],
        };
        let name = Globals::instance_name(&gname, shown);
        let name = self.globals.unique_instance_name(name);
        let subst: Vec<(String, Ty)> = params.iter().cloned().zip(args.iter().cloned()).collect();
        // The bounds the instance's type parameters keep, with the instance's arguments substituted: a field may
        // write `T.Item` through them (`spec/associated-types.md`, AT3).
        let bounds: Vec<(String, Vec<Bound>)> = params
            .iter()
            .zip(&adt_bounds)
            .map(|(p, bs)| (p.clone(), bs.iter().map(|b| self.globals.subst_bound(b, &subst)).collect()))
            .collect();
        let second_class = self.globals.generic_adts[template].contains_views || args.iter().any(Ty::is_second_class);
        let adt_ref = |id| AdtRef { id, name: std::sync::Arc::from(name.as_str()), second_class };
        let (key, ty) = if is_enum {
            let id = self.globals.enums.len();
            self.globals.enums.push(tir::EnumDef {
                name: name.clone(),
                variants: Vec::new(),
                derives: tir::Derives::default(),
                drop_method: None,
                lang: if Some(template) == self.globals.lang_option {
                    Some(tir::LangItem::Option)
                } else if Some(template) == self.globals.lang_result {
                    Some(tir::LangItem::Result)
                } else {
                    None
                },
            });
            let r = adt_ref(id);
            self.globals.enum_refs.push(r.clone());
            self.globals.enum_pkg.push(self.globals.package_of(gmodule));
            let private = self.globals.generic_adts[template].is_priv;
            self.globals.adt_priv.insert((true, id), private);
            self.src.enums.push(crate::session::AdtSrcEntry {
                decl: self.tpl.enums[decl],
                subst,
                bounds: bounds.clone(),
                module: gmodule,
            });
            ((true, id), Ty::Enum(r))
        } else {
            let id = self.globals.structs.len();
            self.globals.structs.push(tir::StructDef {
                name: name.clone(),
                fields: Vec::new(),
                repr_c,
                is_union: self.tpl.structs[decl].is_union,
                packed: self.tpl.structs[decl].packed,
                derives: tir::Derives::default(),
                drop_method: None,
                lang: if Some(template) == self.globals.lang_list {
                    Some(tir::LangItem::List)
                } else if Some(template) == self.globals.lang_list_into_iter {
                    Some(tir::LangItem::ListIntoIter)
                } else if Some(template) == self.globals.lang_map {
                    Some(tir::LangItem::Map)
                } else if Some(template) == self.globals.lang_map_into_iter {
                    Some(tir::LangItem::MapIntoIter)
                } else if Some(template) == self.globals.lang_manually_drop {
                    Some(tir::LangItem::ManuallyDrop)
                } else if Some(template) == self.globals.lang_array_into_iter {
                    Some(tir::LangItem::ArrayIntoIter)
                } else if Some(template) == self.globals.lang_range[0] {
                    Some(tir::LangItem::Range)
                } else if Some(template) == self.globals.lang_range[1] {
                    Some(tir::LangItem::RangeInclusive)
                } else if Some(template) == self.globals.lang_range[2] {
                    Some(tir::LangItem::RangeIter)
                } else if Some(template) == self.globals.lang_range[3] {
                    Some(tir::LangItem::RangeIterInclusive)
                } else {
                    None
                },
            });
            let r = adt_ref(id);
            self.globals.struct_refs.push(r.clone());
            self.globals.struct_pkg.push(self.globals.package_of(gmodule));
            let private = self.globals.generic_adts[template].is_priv;
            self.globals.adt_priv.insert((false, id), private);
            self.src.structs.push(Some(crate::session::AdtSrcEntry {
                decl: self.tpl.structs[decl],
                subst,
                bounds,
                module: gmodule,
            }));
            ((false, id), Ty::Struct(r))
        };
        self.globals.adt_instances.insert((template, args.clone()), key);
        self.globals.adt_origin.insert(key, (template, args.clone()));
        let impls: Vec<ImplTemplate<'t>> = {
            let of = self.tpl.impls_of.get(&template).map(Vec::as_slice).unwrap_or_default();
            of.iter().map(|&i| self.tpl.impls[i].clone()).collect()
        };
        // Only its own package can have made an instance with a package-private argument. An impl block of another one
        // is code the program has there when it calls it, as on any instance of a library. So is a block of a package
        // the checked one does not depend on: nothing here can call it, and its archive would hold code that needs the
        // native libraries of a package the program may not use (issue #2057).
        let owner = self
            .globals
            .private_adt_key(&ty)
            .map(|(is_enum, id)| if is_enum { self.globals.enum_pkg[id] } else { self.globals.struct_pkg[id] });
        for imp in &impls {
            let before = self.fn_items.len();
            let package = self.globals.package_of(imp.module);
            let on_demand = owner.is_some_and(|owner| owner != package) || !self.can_use_package(package);
            self.apply_impl(imp, args.clone(), &ty, on_demand, diags);
            if on_demand {
                self.on_demand_fns.extend((before..self.fn_items.len()).filter(|&i| !self.fn_items[i].symbolic));
            }
        }
    }

    /// Whether the code this round checks can name something of `package`: the library of a library round, the library
    /// being built, or else a root package, is it or depends on it.
    fn can_use_package(&mut self, package: usize) -> bool {
        let usable = self.usable_packages.get_or_insert_with(|| {
            // A library round checks the package it added last.
            let checked = if self.library { Some(self.globals.packages.len() - 1) } else { self.built_library };
            let own = |(i, p): (usize, &crate::globals::PackageInfo)| {
                p.name == "std" || checked.map_or(p.is_root, |checked| checked == i)
            };
            self.globals.packages_reached_from(self.globals.packages.iter().enumerate().map(own).collect())
        });
        usable[package]
    }

    /// Gives the instance `ty` of a generic type with the arguments `args` the methods of one impl block, when the
    /// block is for that instance.
    fn apply_impl(&mut self, imp: &ImplTemplate<'t>, args: Vec<Ty>, ty: &Ty, on_demand: bool, diags: &mut Diagnostics) {
        let (params, adt_bounds) = {
            let g = &self.globals.generic_adts[imp.template];
            (g.params.clone(), g.bounds.clone())
        };
        let symbolic = args.iter().any(|a| self.globals.ty_has_param(a));
        let identity = args.iter().zip(&params).all(|(a, p)| matches!(a, Ty::Param(n) if **n == **p));
        // The block applies to the instances its arguments match (`spec/impls.md`, IM1).
        let Some(isubst) = self.globals.match_impl_args(&imp.params, &imp.args, &args) else { return };
        // A clause that names a free parameter (IM11) depends on the call, so each method checks it there.
        let mentions_free = |n: &String, bounds: &[Bound]| {
            imp.free.contains(n) || bounds.iter().any(|b| imp.free.iter().any(|f| self.globals.bound_mentions(b, f)))
        };
        let met = symbolic
            || imp.wheres.iter().all(|(n, bounds)| {
                let arg = isubst.iter().find(|(m, _)| m == n).map(|(_, t)| t);
                mentions_free(n, bounds)
                    || arg.is_none_or(|arg| bounds.iter().all(|b| self.globals.satisfies_with(arg, b, &[], &isubst)))
            });
        if !met {
            return;
        }
        // A name the block gives a whole argument carries that parameter's declared bounds.
        let mut env: Vec<(String, Vec<Bound>)> = Vec::new();
        for (written, bounds) in imp.args.iter().zip(&adt_bounds) {
            if let Ty::Param(n) = written
                && !env.iter().any(|(m, _)| m == &**n)
            {
                env.push((n.to_string(), bounds.clone()));
            }
        }
        env.extend(imp.wheres.iter().cloned());
        // The instance an impl on specific arguments is declared for is the one that checks its bodies; the
        // type's identity instance checks the impls that cover every instance.
        let own = !crate::impl_match::is_plain_pattern(&imp.args) && imp.args == args;
        // A free parameter named like one of the type's own parameters (`T` in `Option<C>: FromIterator<Option<T>>`,
        // where `Option` declares `T`) would be captured on the identity instance, which maps `C` to `T`; such a
        // block is checked on the instance whose arguments are its pattern (`Option<C>`) instead (IM11).
        let captured = imp.free.iter().any(|f| params.contains(f));
        let check_body = !symbolic || (identity && !captured) || own || (captured && imp.args == args);
        if imp.is_drop {
            let scope = MethodScope { subst: &isubst, bounds: &env, free: &imp.free, symbolic, check_body };
            self.register_generic_drop(imp.decl, imp.module, ty, &scope, diags);
            return;
        }
        let iface = imp.iface.map(|i| {
            let args: Vec<Ty> = imp.iface_args.iter().map(|a| self.globals.subst_ty(a, &isubst)).collect();
            (i, args)
        });
        let scope = MethodScope { subst: &isubst, bounds: &env, free: &imp.free, symbolic, check_body };
        self.register_methods(imp.decl, imp.module, iface, ty, scope, on_demand, diags);
    }

    /// Gives the instances an earlier round made (`spec/ctlib.md`, CL11) the methods of the impl blocks this round
    /// registered from `first` on: an instance made in this round finds them when it is made.
    pub(crate) fn add_impls_to_library_instances(&mut self, first: usize, diags: &mut Diagnostics) {
        let impls: Vec<ImplTemplate<'t>> = (first..self.tpl.impls.len()).map(|i| self.tpl.impls[i].clone()).collect();
        if impls.iter().all(|imp| imp.template >= self.start.generic_adt) {
            return;
        }
        let mut instances: Vec<((bool, usize), usize, Vec<Ty>)> = (self.globals.adt_origin.iter())
            .filter(|(key, _)| key.1 < if key.0 { self.start.enumeration } else { self.start.strukt })
            .filter(|(_, (template, _))| impls.iter().any(|imp| imp.template == *template))
            .map(|(&key, (template, args))| (key, *template, args.clone()))
            .collect();
        instances.sort_unstable_by_key(|(key, ..)| *key);
        for ((is_enum, id), template, args) in instances {
            let ty = match is_enum {
                true => Ty::Enum(self.globals.enum_refs[id].clone()),
                false => Ty::Struct(self.globals.struct_refs[id].clone()),
            };
            for imp in impls.iter().filter(|imp| imp.template == template) {
                let before = self.fn_items.len();
                // The block's body is checked on its pattern's instance; on an instance only the library asked for,
                // it is code the program has when it calls it.
                let on_demand = imp.args != args;
                self.apply_impl(imp, args.clone(), &ty, on_demand, diags);
                if on_demand {
                    let added = before..self.fn_items.len();
                    self.on_demand_fns.extend(added.filter(|&i| !self.fn_items[i].symbolic));
                }
            }
        }
    }

    /// Makes the function for a generic function and these arguments.
    fn allocate_fn(&mut self, template: usize, args: Vec<Ty>) {
        let g = &self.globals.generic_fns[template];
        let subst: Vec<(String, Ty)> = g.params.iter().cloned().zip(args.iter().cloned()).collect();
        // A generic extension method is an ordinary function whose first parameter is `self`; its instance
        // takes the receiver type with the arguments substituted (`spec/extensions.md`, EX7).
        let self_ty = g.recv.as_ref().map(|recv| self.globals.subst_ty(recv, &subst));
        let (decl, module, is_unsafe) = (g.decl, g.module, g.is_unsafe);
        // A const parameter keeps its declared type, which its value in the body has (CG5): `const P: u8` reads
        // as a `u8` and `const S: str` as a `str`. The interface bounds are met by the arguments and are not kept.
        let const_types: Vec<(String, Vec<Bound>)> = g
            .params
            .iter()
            .zip(&g.bounds)
            .filter_map(|(p, bs)| Globals::const_param_ty(bs).map(|t| (p.clone(), vec![Bound::ConstOf(t.clone())])))
            .collect();
        let name = Globals::instance_name(&g.name, &args);
        let name = self.globals.unique_instance_name(name);
        let item = FnItem {
            decl: self.tpl.fns[decl],
            name,
            module,
            self_ty,
            subst,
            bounds: const_types,
            symbolic: false,
            check_body: true,
            is_unsafe,
            is_exported: false,
        };
        if let Some(&origin) = self.globals.call_origins.borrow().get(&(false, template, args.clone())) {
            self.globals.instance_origins.insert(item.name.clone(), origin);
        }
        let id = self.push_fn(item);
        self.globals.fn_instances.insert((template, args), id);
    }

    /// Makes the function for one instantiation of a generic method.
    fn allocate_method(&mut self, template: usize, args: Vec<Ty>) {
        let t = &self.tpl.methods[template];
        let mut subst: Vec<(String, Ty)> = t.params.iter().cloned().zip(args.iter().cloned()).collect();
        subst.extend(t.base_subst.iter().cloned());
        let mut bounds: Vec<(String, Vec<Bound>)> = Vec::new();
        for (p, bs) in t.params.iter().zip(&t.bounds) {
            bounds.push((p.clone(), bs.clone()));
        }
        bounds.extend(t.base_bounds.iter().cloned());
        let symbolic = args.iter().any(|a| self.globals.ty_has_param(a))
            || t.base_subst.iter().any(|(_, ty)| self.globals.ty_has_param(ty))
            || t.self_ty.as_ref().is_some_and(|ty| self.globals.ty_has_param(ty));
        let name = Globals::instance_name(&t.name, &args);
        let (decl, module, self_ty, is_unsafe) = (t.decl, t.module, t.self_ty.clone(), t.is_unsafe);
        let name = self.globals.unique_instance_name(name);
        let item = FnItem {
            decl,
            name,
            module,
            self_ty,
            subst,
            bounds,
            symbolic,
            check_body: !symbolic,
            is_unsafe,
            is_exported: false,
        };
        if let Some(&origin) = self.globals.call_origins.borrow().get(&(true, template, args.clone())) {
            self.globals.instance_origins.insert(item.name.clone(), origin);
        }
        let id = self.push_fn(item);
        self.globals.method_instances.insert((template, args), id);
    }

    /// Creates the template and identity function of an interface default method for a built-in receiver type
    /// (a slice, a list iterator, ...), which has no impl block to register it.
    fn allocate_builtin_template(
        &mut self,
        iface: usize,
        method: usize,
        self_ty: Ty,
        iface_args: Vec<Ty>,
        diags: &mut Diagnostics,
    ) {
        let info = &self.globals.interfaces[iface];
        let name = info.name.clone();
        let module = info.module;
        let params = info.params.clone();
        let iface_bounds = info.bounds.clone();
        let decl: &'t ast::FnDecl = &self.tpl.ifaces[iface].methods[method].decl;
        let base_subst: Vec<(String, Ty)> = params.iter().cloned().zip(iface_args.iter().cloned()).collect();
        let mut base_bounds: Vec<(String, Vec<Bound>)> =
            vec![("Self".to_string(), vec![Bound::User(iface, iface_args.clone())])];
        for (p, bs) in params.iter().zip(&iface_bounds) {
            base_bounds.push((p.clone(), bs.iter().map(|b| self.globals.subst_bound(b, &base_subst)).collect()));
        }
        let method_params: Vec<String> = decl.generics.iter().map(|g| g.name.name.clone()).collect();
        let method_bounds = crate::declare::method_bounds(decl, &base_subst, &self.globals, module, diags);
        let mut subst: Vec<(String, Ty)> = Vec::new();
        for p in &method_params {
            subst.push((p.clone(), crate::generics::param_ty(p)));
        }
        subst.extend(base_subst.iter().cloned());
        let mut bounds: Vec<(String, Vec<Bound>)> = Vec::new();
        for (p, bs) in method_params.iter().zip(&method_bounds) {
            bounds.push((p.clone(), bs.clone()));
        }
        bounds.extend(base_bounds.iter().cloned());
        let item = FnItem {
            decl,
            name: format!("{name}.{}", decl.name.name),
            module,
            self_ty: Some(self_ty.clone()),
            subst,
            bounds,
            symbolic: true,
            check_body: true,
            is_unsafe: decl.is_unsafe,
            is_exported: false,
        };
        let identity = self.push_fn(item);
        let template = crate::session::MethodTemplate {
            decl,
            identity,
            name: format!("{self_ty}.{}", decl.name.name),
            module,
            self_ty: Some(self_ty.clone()),
            base_subst,
            base_bounds,
            params: method_params,
            bounds: method_bounds,
            free_bounds: Vec::new(),
            is_unsafe: decl.is_unsafe,
        };
        let index = self.tpl.methods.len();
        self.tpl.methods.push(template);
        self.globals.builtin_method_templates.insert(
            (iface, method, self_ty, iface_args),
            crate::generics::GenericMethod {
                template: index,
                identity,
                params: self.tpl.methods[index].params.clone(),
                bounds: self.tpl.methods[index].bounds.clone(),
                hidden: decl.generics.iter().any(|g| g.hidden),
            },
        );
    }

    fn is_checked_package(&self, package: usize) -> bool {
        if self.library {
            package == self.globals.packages.len() - 1
        } else if let Some(built) = self.built_library {
            package == built
        } else {
            self.globals.packages[package].is_root
        }
    }

    fn is_checked_span(&self, span: Span) -> bool {
        self.globals.modules.iter().find(|m| m.file == span.file).is_some_and(|m| self.is_checked_package(m.package))
    }

    fn ty_mentions_checked_package(&self, ty: &Ty) -> bool {
        let mut seen = std::collections::HashSet::new();
        self.ty_mentions_checked_package_with(ty, &mut seen)
    }

    fn ty_mentions_checked_package_with(&self, ty: &Ty, seen: &mut std::collections::HashSet<(bool, usize)>) -> bool {
        match ty {
            Ty::Struct(r) => {
                if self.is_checked_package(self.globals.struct_pkg[r.id]) {
                    return true;
                }
                if !seen.insert((false, r.id)) {
                    return false;
                }
                self.globals
                    .adt_origin
                    .get(&(false, r.id))
                    .is_some_and(|(_, args)| args.iter().any(|a| self.ty_mentions_checked_package_with(a, seen)))
            }
            Ty::Enum(r) => {
                if self.is_checked_package(self.globals.enum_pkg[r.id]) {
                    return true;
                }
                if !seen.insert((true, r.id)) {
                    return false;
                }
                self.globals
                    .adt_origin
                    .get(&(true, r.id))
                    .is_some_and(|(_, args)| args.iter().any(|a| self.ty_mentions_checked_package_with(a, seen)))
            }
            Ty::Ref { inner, .. } | Ty::Slice(inner) | Ty::Array(inner, _) | Ty::CPtr(inner) | Ty::Heap(inner, _) => {
                self.ty_mentions_checked_package_with(inner, seen)
            }
            Ty::Tuple(ts) => ts.iter().any(|t| self.ty_mentions_checked_package_with(t, seen)),
            Ty::Fn { sig, .. } => {
                sig.params.iter().any(|t| self.ty_mentions_checked_package_with(t, seen))
                    || self.ty_mentions_checked_package_with(&sig.ret, seen)
            }
            Ty::Any(a) => a.args.iter().any(|t| self.ty_mentions_checked_package_with(t, seen)),
            Ty::Projection { self_ty, args, .. } => {
                self.ty_mentions_checked_package_with(self_ty, seen)
                    || args.iter().any(|t| self.ty_mentions_checked_package_with(t, seen))
            }
            Ty::TryFromError { self_ty: a, source: b } | Ty::FieldOf { base: a, name: b } => {
                self.ty_mentions_checked_package_with(a, seen) || self.ty_mentions_checked_package_with(b, seen)
            }
            _ => false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_monomorph_budget(
        &mut self,
        kind: TemplateKind,
        template: usize,
        args: &[Ty],
        extra: Option<&Ty>,
        what: &str,
        name: &str,
        decl_span: Span,
        call_span: Option<Span>,
        diags: &mut Diagnostics,
    ) -> bool {
        let mut depth = self.globals.max_type_depth(args);
        if let Some(ty) = extra {
            depth = depth.max(self.globals.ty_depth(ty));
        }
        if depth > MAX_TYPE_DEPTH {
            if !std::mem::replace(&mut self.instance_limit_reported, true) {
                let mut all = args.to_vec();
                all.extend(extra.cloned());
                self.globals.report_depth_limit(diags, call_span, what, name, decl_span, &all, depth);
            }
            return false;
        }
        // Only charge instantiations driven by the checked package(s) to the per-item expanding budget so
        // precompiled library builds and from-source builds account identically (check_ctlib).
        let in_checked = self.is_checked_span(decl_span)
            || call_span.is_some_and(|s| self.is_checked_span(s))
            || args.iter().chain(extra).any(|t| self.ty_mentions_checked_package(t));
        if !in_checked {
            return true;
        }
        let is_root = call_span.is_some_and(|s| self.globals.is_root_span(s));
        let budget = self
            .template_budgets
            .entry((kind, template))
            .or_insert_with(|| TemplateBudget { name: name.to_string(), ..TemplateBudget::default() });
        budget.count += 1;
        budget.max_depth = budget.max_depth.max(depth);
        budget.distinct_depths |= 1u128 << depth.min(127);
        if budget.first_call.is_none() {
            budget.first_call = call_span;
        }
        if call_span.is_some() {
            budget.last_call = call_span;
        }
        if is_root {
            budget.last_root_call = call_span;
        }
        let distinct_levels = budget.distinct_depths.count_ones();
        let count = budget.count;
        let max_depth = budget.max_depth;
        let first_call = budget.first_call;
        let last_call = budget.last_root_call.or(budget.last_call);
        if count >= MAX_EXPANDING_INSTANCES_PER_ITEM
            && max_depth >= EXPANDING_DEPTH_THRESHOLD
            && distinct_levels >= EXPANDING_DEPTH_LEVELS
        {
            if !std::mem::replace(&mut self.instance_limit_reported, true) {
                let mut all = args.to_vec();
                all.extend(extra.cloned());
                self.globals.report_expanding_budget(
                    diags,
                    last_call.or(call_span),
                    first_call,
                    what,
                    name,
                    decl_span,
                    &all,
                    count,
                    max_depth,
                    distinct_levels,
                );
            }
            return false;
        }
        true
    }

    fn check_drain_depth(
        &mut self,
        args: &[Ty],
        extra: Option<&Ty>,
        what: &str,
        name: &str,
        decl_span: Span,
        diags: &mut Diagnostics,
    ) -> bool {
        let mut depth = self.globals.max_type_depth(args);
        if let Some(ty) = extra {
            depth = depth.max(self.globals.ty_depth(ty));
        }
        if depth <= MAX_TYPE_DEPTH {
            return true;
        }
        if !std::mem::replace(&mut self.instance_limit_reported, true) {
            let mut all = args.to_vec();
            all.extend(extra.cloned());
            self.globals.report_depth_limit(diags, None, what, name, decl_span, &all, depth);
        }
        false
    }

    /// Allocates what the last pass asked for. Returns whether anything was allocated, which means the pass has to
    /// be repeated.
    ///
    /// At the instance limit it reports the error once and allocates nothing more. What it already allocated still
    /// counts as allocated (the result is `true`), so the next pass resolves those instances before any body is
    /// checked against them; the requests it drops come back as `Error` types, which add no diagnostics of their own.
    pub(crate) fn drain(&mut self, file: FileId, diags: &mut Diagnostics) -> bool {
        let requests = std::mem::take(&mut *self.globals.requests.borrow_mut());
        // Nothing is allocated after a limit was reported. A type that grows with each instance would be asked for
        // again by every pass, and what each pass then costs grows with it.
        if self.instance_limit_reported {
            return false;
        }
        let mut any = false;
        for r in requests {
            if self.fn_items.len() + self.globals.structs.len() + self.globals.enums.len() > MAX_ITEMS {
                if !std::mem::replace(&mut self.instance_limit_reported, true) {
                    let mut top: Vec<(&str, usize, usize)> =
                        self.template_budgets.values().map(|b| (b.name.as_str(), b.count, b.max_depth)).collect();
                    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
                    let d = diags.error(
                        Code::INSTANTIATION_LIMIT,
                        nowhere(file),
                        "too many generic instantiations; a generic type or function may instantiate itself without end",
                    );
                    if !top.is_empty() {
                        let summary: Vec<String> = top
                            .iter()
                            .take(4)
                            .map(|(n, c, depth)| format!("`{n}` ({c} instances, max depth {depth})"))
                            .collect();
                        d.note_without_span(format!(
                            "largest generic instantiation contributors: {}",
                            summary.join(", ")
                        ));
                    }
                }
                return any;
            }
            match r {
                Request::Adt(template, args, call_span) => {
                    if !self.globals.adt_instances.contains_key(&(template, args.clone())) {
                        let (name, decl_span) = {
                            let g = &self.globals.generic_adts[template];
                            (g.name.clone(), g.decl_span)
                        };
                        if !self.check_monomorph_budget(
                            TemplateKind::Adt,
                            template,
                            &args,
                            None,
                            "type",
                            &name,
                            decl_span,
                            call_span,
                            diags,
                        ) {
                            return any;
                        }
                        self.allocate_adt(template, args, diags);
                        any = true;
                    }
                }
                // A body checked before an instance it names exists sees `Error` in its place, and may ask for a
                // function of that type. That is not an instance of the program: the next round asks again.
                Request::Func(_, ref args) | Request::Method(_, ref args) if args.iter().any(ty_has_error) => {}
                Request::Func(template, args) => {
                    if !self.globals.fn_instances.contains_key(&(template, args.clone())) {
                        let (name, decl_span) = {
                            let g = &self.globals.generic_fns[template];
                            (g.name.clone(), self.globals.fn_spans[g.identity.0])
                        };
                        let call_span =
                            self.globals.call_origins.borrow().get(&(false, template, args.clone())).copied();
                        if !self.check_monomorph_budget(
                            TemplateKind::Func,
                            template,
                            &args,
                            None,
                            "function",
                            &name,
                            decl_span,
                            call_span,
                            diags,
                        ) {
                            return any;
                        }
                        self.allocate_fn(template, args);
                        any = true;
                    }
                }
                Request::Method(template, args) => {
                    if !self.globals.method_instances.contains_key(&(template, args.clone())) {
                        let (name, decl_span, self_ty) = {
                            let t = &self.tpl.methods[template];
                            (t.name.clone(), t.decl.name.span, t.self_ty.clone())
                        };
                        let call_span =
                            self.globals.call_origins.borrow().get(&(true, template, args.clone())).copied();
                        if !self.check_monomorph_budget(
                            TemplateKind::Method,
                            template,
                            &args,
                            self_ty.as_ref(),
                            "method",
                            &name,
                            decl_span,
                            call_span,
                            diags,
                        ) {
                            return any;
                        }
                        self.allocate_method(template, args);
                        any = true;
                    }
                }
                Request::DeferredMethod(key, name) => {
                    any |= self.create_deferred_method(key, name, diags);
                }
                Request::BuiltinMethodTemplate { iface, method, self_ty, iface_args } => {
                    let key = (iface, method, self_ty.clone(), iface_args.clone());
                    if !self.globals.builtin_method_templates.contains_key(&key) {
                        let (name, decl_span) = {
                            let decl = &self.tpl.ifaces[iface].methods[method].decl;
                            (format!("{}.{}", self.globals.interfaces[iface].name, decl.name.name), decl.name.span)
                        };
                        if !self.check_drain_depth(&iface_args, Some(&self_ty), "method", &name, decl_span, diags) {
                            return any;
                        }
                        self.allocate_builtin_template(iface, method, self_ty, iface_args, diags);
                        any = true;
                    }
                }
            }
        }
        any
    }
}
