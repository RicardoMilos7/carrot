//! Instances of generic types and functions: allocating the struct, enum, or function for one argument list.

use crate::generics::{Bound, Request};
use crate::globals::{Globals, adt_key};
use crate::impls::MethodScope;
use crate::resolve::ty_has_error;
use crate::session::{FnItem, ImplTemplate, Sema};
use carrot_diag::{Code, Diagnostics, Span};
use carrot_syntax::ast;
use carrot_tir::{self as tir, AdtRef, Ty};
use std::hash::{Hash, Hasher};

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

    /// Allocates what the last pass asked for. Returns whether anything was allocated, which means the pass has to
    /// be repeated.
    ///
    /// Every request that is not part of a recursion that grows is allocated. The ones that are go through
    /// [`Chains::width`]: only the longest chains go on while a recursion runs, so one that never ends reaches the
    /// limit before its branches fill the memory (`spec/monomorphization.md`, MI4). The others wait for a later pass.
    ///
    /// Past the limit it reports the error once, as the only diagnostic of `diags`, and allocates nothing more. What it
    /// already allocated still counts as allocated (the result is `true`), so the next pass resolves those instances
    /// before any body is checked against them; the requests it drops come back as `Error` types, which add no
    /// diagnostics of their own.
    pub(crate) fn drain(&mut self, diags: &mut Diagnostics) -> bool {
        self.globals.claim_requests(None);
        let requests = std::mem::take(&mut *self.globals.requests.borrow_mut());
        let requesters = std::mem::take(&mut *self.globals.requesters.borrow_mut());
        // Nothing is allocated after the limit was reported. A type that grows with each instance would be asked for
        // again by every pass, and what each pass then costs grows with it.
        if self.instance_limit_reported {
            return false;
        }
        let mut any = false;
        let mut growing: Vec<(Request, Link)> = Vec::new();
        for (request, parent) in requests.into_iter().zip(requesters) {
            if self.is_allocated(&request) {
                continue;
            }
            let link = self.link_for(&request, parent);
            if link.depth > self.instantiation_depth {
                self.report_instantiation_depth(&request, link, diags);
                return any;
            }
            if link.depth == 0 {
                any |= self.allocate(request, link, diags);
            } else {
                growing.push((request, link));
            }
        }
        let longest = growing.iter().map(|(_, link)| link.length).max().unwrap_or(0);
        let depth = growing.iter().map(|(_, link)| link.depth).max().unwrap_or(0);
        let width = self.chains.width(longest, depth, growing.len());
        if growing.len() > width {
            growing.sort_by_key(|(_, link)| std::cmp::Reverse(link.length));
        }
        let mut allocated = 0;
        for (request, link) in growing {
            // What is left out is asked for again: an item that names a missing instance is resolved or checked again.
            if allocated == width {
                break;
            }
            allocated += usize::from(self.allocate(request, link, diags));
        }
        any || allocated > 0
    }

    /// Whether there is nothing to allocate for `request`.
    fn is_allocated(&self, request: &Request) -> bool {
        match request {
            Request::Adt(template, args, _) => self.globals.adt_instances.contains_key(&(*template, args.clone())),
            // A body checked before an instance it names exists sees `Error` in its place, and may ask for a function
            // of that type. That is not an instance of the program: the next round asks again.
            Request::Func(_, args) | Request::Method(_, args) if args.iter().any(ty_has_error) => true,
            Request::Func(template, args) => self.globals.fn_instances.contains_key(&(*template, args.clone())),
            Request::Method(template, args) => self.globals.method_instances.contains_key(&(*template, args.clone())),
            Request::DeferredMethod(key, name) => {
                self.globals.methods.get(*key, name).is_none_or(|m| m.created().is_some())
            }
            Request::BuiltinMethodTemplate { iface, method, self_ty, iface_args } => {
                let key = (*iface, *method, self_ty.clone(), iface_args.clone());
                self.globals.builtin_method_templates.contains_key(&key)
            }
        }
    }

    /// Allocates what `request` asks for, at `link` of its chain. Returns whether there was anything to allocate: two
    /// passes, or two bodies of one, can ask for the same instance.
    fn allocate(&mut self, request: Request, link: Link, diags: &mut Diagnostics) -> bool {
        if self.is_allocated(&request) {
            return false;
        }
        let index = self.chains.links.len();
        let first_fn = self.fn_items.len();
        self.chains.links.push(link);
        match request {
            Request::Adt(template, args, _) => {
                let key = (template, args.clone());
                self.allocate_adt(template, args, diags);
                let made = self.globals.adt_instances[&key];
                self.chains.adts.insert(made, index);
                // Its methods are found through the type (`Sema::link_of_fn`).
                self.chains.links[index].made = Made::Adt(made);
                self.globals.claim_requests(Some(index));
                return true;
            }
            Request::Func(template, args) => self.allocate_fn(template, args),
            Request::Method(template, args) => self.allocate_method(template, args),
            Request::DeferredMethod(key, name) => {
                self.create_deferred_method(key, name, diags);
            }
            Request::BuiltinMethodTemplate { iface, method, self_ty, iface_args } => {
                self.allocate_builtin_template(iface, method, self_ty, iface_args, diags);
            }
        }
        self.chains.links[index].made = Made::Func(first_fn);
        for id in first_fn..self.fn_items.len() {
            self.chains.fns.insert(id, index);
        }
        self.globals.claim_requests(Some(index));
        true
    }

    /// The link of the instance function `id` belongs to: its own, or that of the type it is a method of. `None` for
    /// code that is not generic, and for an instance an earlier round made (`spec/ctlib.md`, CL11).
    pub(crate) fn link_of_fn(&self, id: usize) -> Option<usize> {
        if let Some(&link) = self.chains.fns.get(&id) {
            return Some(link);
        }
        if self.chains.adts.is_empty() {
            return None;
        }
        self.link_of_adt(adt_key(self.fn_items[id].self_ty.as_ref()?)?)
    }

    pub(crate) fn link_of_adt(&self, key: (bool, usize)) -> Option<usize> {
        self.chains.adts.get(&key).copied()
    }

    /// The link `request` gets when the instance at `parent` asks for it.
    fn link_for(&self, request: &Request, parent: Option<usize>) -> Link {
        let (template, args, self_ty) = match request {
            Request::Adt(template, args, _) => (TemplateKey::Adt(*template), &args[..], None),
            Request::Func(template, args) => (TemplateKey::Func(*template), &args[..], None),
            Request::Method(template, args) => {
                let t = &self.tpl.methods[*template];
                (TemplateKey::Method(std::ptr::from_ref(t.decl).addr()), &args[..], t.self_ty.clone())
            }
            Request::DeferredMethod(key, name) => {
                let decl = self.globals.methods.get(*key, name).and_then(|m| match m.func {
                    crate::methods::Func::Deferred(source) => self.deferred_srcs[source].as_ref(),
                    _ => None,
                });
                let template = decl.map_or(0, |d| std::ptr::from_ref(d.decl).addr());
                (TemplateKey::Method(template), &[][..], decl.map(|d| d.self_ty.clone()))
            }
            Request::BuiltinMethodTemplate { iface, method, self_ty, iface_args } => {
                let decl = &self.tpl.ifaces[*iface].methods[*method].decl;
                (TemplateKey::Method(std::ptr::from_ref(decl).addr()), &iface_args[..], Some(self_ty.clone()))
            }
        };
        let call = match request {
            Request::Adt(_, _, call) => *call,
            Request::Func(template, args) => {
                self.globals.call_origins.borrow().get(&(false, *template, args.clone())).copied()
            }
            Request::Method(template, args) => {
                self.globals.call_origins.borrow().get(&(true, *template, args.clone())).copied()
            }
            _ => None,
        };
        let size = self.globals.type_size(args.iter().chain(&self_ty));
        let mut link = Link {
            template,
            parent,
            length: 1,
            depth: 0,
            nesting: size.nesting,
            values: size.values,
            call,
            made: Made::Nothing,
        };
        let Some(parent) = parent else { return link };
        link.length = self.chains.links[parent].length + 1;
        if let Some(outer) = self.chains.from(parent).find(|outer| outer.template == template) {
            let grows = size.nesting > outer.nesting || (size.values != 0 && size.values != outer.values);
            link.depth = outer.depth + usize::from(grows);
            link.nesting = size.nesting.max(outer.nesting);
        }
        link
    }

    /// Reports `E0181` for `request`, whose `link` is past the limit, in place of everything `diags` holds: what else a
    /// pass found follows from the instances that are missing.
    fn report_instantiation_depth(&mut self, request: &Request, link: Link, diags: &mut Diagnostics) {
        self.instance_limit_reported = true;
        *diags = Diagnostics::default();
        let limit = self.instantiation_depth;
        let globals = &self.globals;
        let method_name = |self_ty: &Ty, name: &str| format!("{self_ty}.{name}");
        let (what, name, instance, decl) = match request {
            Request::Adt(template, args, _) => {
                let g = &globals.generic_adts[*template];
                ("type", g.name.clone(), Globals::instance_name(&g.name, args), g.decl_span)
            }
            Request::Func(template, args) => {
                let g = &globals.generic_fns[*template];
                ("function", g.name.clone(), Globals::instance_name(&g.name, args), globals.fn_spans[g.identity.0])
            }
            Request::Method(template, args) => {
                let t = &self.tpl.methods[*template];
                let name = t.decl.name.name.clone();
                ("method", name, Globals::instance_name(&t.name, args), t.decl.name.span)
            }
            Request::DeferredMethod(key, name) => {
                let method = globals.methods.get(*key, name).expect("a deferred method is registered");
                let ty = match key {
                    (true, id) => Ty::Enum(globals.enum_refs[*id].clone()),
                    (false, id) => Ty::Struct(globals.struct_refs[*id].clone()),
                };
                ("method", name.clone(), method_name(&ty, name), method.span)
            }
            Request::BuiltinMethodTemplate { iface, method, self_ty, .. } => {
                let name = &self.tpl.ifaces[*iface].methods[*method].decl.name;
                ("method", name.name.clone(), method_name(self_ty, &name.name), name.span)
            }
        };
        let chain: Vec<&Link> = link.parent.into_iter().flat_map(|parent| self.chains.from(parent)).collect();
        // The nearest place in the program's own packages: a use there is what its reader can change, or else a
        // declaration there that takes part.
        let own_call = std::iter::once(&link)
            .chain(chain.iter().copied())
            .find_map(|l| l.call.filter(|&s| globals.is_root_span(s)));
        let own_decl = || {
            std::iter::once(decl)
                .chain(chain.iter().filter_map(|l| self.declaration_of(l)))
                .find(|&span| globals.is_root_span(span))
        };
        let span = own_call.or_else(own_decl).or(link.call).unwrap_or(decl);
        let d = diags.error(
            Code::INSTANTIATION_LIMIT,
            span,
            format!(
                "recursion limit reached while instantiating `{name}`: the generic {what} instantiates itself with ever larger arguments, more than {limit} levels deep"
            ),
        );
        d.label(span, format!("instantiates `{name}` past the limit of {limit}"));
        if decl != span {
            d.label(decl, format!("generic {what} `{name}` declared here"));
        }
        // From the first instance, which code that is not generic asked for, to the last.
        const FIRST: usize = 4;
        const LAST: usize = 2;
        let mut shown: Vec<String> = Vec::new();
        for (i, l) in chain.iter().rev().enumerate() {
            if i < FIRST || i + LAST > chain.len() {
                let name = match l.made {
                    Made::Func(id) => self.fn_items[id].name.as_str(),
                    Made::Adt((true, id)) => globals.enums[id].name.as_str(),
                    Made::Adt((false, id)) => globals.structs[id].name.as_str(),
                    Made::Nothing => continue,
                };
                shown.push(format!("`{}`", shorten(name)));
            } else if i == FIRST {
                shown.push(format!("({} more)", chain.len() + 1 - FIRST - LAST));
            }
        }
        shown.push(format!("`{}`", shorten(&instance)));
        d.help(format!("instantiation chain, each made by the one before: {}", shown.join(" -> ")));
        d.help(
            "make the recursion use the same type arguments at every step, for example behind `any Interface`, so that it ends",
        );
        d.help(format!(
            "if it does end, raise the limit: `--instantiation-depth {0}`, or `instantiation-depth = {0}` in `[package]` of `carrot.toml`",
            limit.saturating_mul(2)
        ));
    }

    /// Where the generic of `link` is declared.
    fn declaration_of(&self, link: &Link) -> Option<Span> {
        match link.made {
            Made::Func(id) => Some(self.globals.fn_spans[id]),
            Made::Adt(key) => {
                self.globals.adt_origin.get(&key).map(|(template, _)| self.globals.generic_adts[*template].decl_span)
            }
            Made::Nothing => None,
        }
    }
}

/// How deep a generic may instantiate itself with ever larger arguments, unless `--instantiation-depth` or the
/// manifest says otherwise (`spec/monomorphization.md`, MI3). The same as rustc's recursion limit.
pub const DEFAULT_INSTANTIATION_DEPTH: usize = 128;

/// The declaration an instance is made from. A method is known by its declaration's address, which the instances of its
/// type share.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TemplateKey {
    Adt(usize),
    Func(usize),
    Method(usize),
}

/// What was allocated for a link, for diagnostics.
#[derive(Clone, Copy)]
enum Made {
    Nothing,
    Func(usize),
    Adt((bool, usize)),
}

/// One instance of a generic, and the instance whose signature, fields, or body asked for it first.
pub(crate) struct Link {
    template: TemplateKey,
    /// `None` when code that is not generic asked for it.
    parent: Option<usize>,
    /// How many instances the chain has up to this one.
    length: usize,
    /// How many times the chain instantiated this template with larger arguments than before: what the limit bounds
    /// (`spec/monomorphization.md`, MI2).
    depth: usize,
    /// The deepest type arguments the chain gave this template.
    nesting: usize,
    /// The const arguments, see [`TypeSize::values`].
    values: u64,
    /// The call or the type that asked for it.
    call: Option<Span>,
    made: Made,
}

/// The instances this round made, each with the one that asked for it (`spec/monomorphization.md`).
#[derive(Default)]
pub(crate) struct Chains {
    links: Vec<Link>,
    /// The link of each function made for a request; a method made with its type has none.
    fns: tir::FxHashMap<usize, usize>,
    adts: tir::FxHashMap<(bool, usize), usize>,
    /// The longest chain of a growing recursion so far.
    longest: usize,
    /// How many passes since it got longer left instances waiting.
    stalled: usize,
}

impl Chains {
    /// How many of the `waiting` instances of growing recursions a pass allocates, when the longest chain of them has
    /// `longest` instances and the deepest is `depth` deep (MI4). The deeper the recursion, the fewer: at a small depth all of them, as in most programs, and far down
    /// enough to follow a few branches. While the chains get longer they may be endless. When they have not for a few
    /// passes, what waits is a finite set, or what a chain needs to go on, and more of it is let through.
    fn width(&mut self, longest: usize, depth: usize, waiting: usize) -> usize {
        const AT_DEPTH_1: usize = 256;
        const LEAST: usize = 2;
        const PASSES_PER_STEP: usize = 4;
        if longest > self.longest {
            self.longest = longest;
            self.stalled = 0;
        }
        let start = (AT_DEPTH_1 / depth.saturating_mul(depth).max(1)).max(LEAST);
        let width = start << (self.stalled / PASSES_PER_STEP).min(32);
        if waiting > width {
            self.stalled += 1;
        }
        width
    }

    /// The links from `start` back to the first of its chain.
    fn from(&self, start: usize) -> impl Iterator<Item = &Link> {
        std::iter::successors(Some(&self.links[start]), |link| link.parent.map(|parent| &self.links[parent]))
    }
}

/// How large the arguments of an instance are. A generic that instantiates itself without end has arguments that nest
/// ever deeper, or const arguments that change.
#[derive(Default)]
pub(crate) struct TypeSize {
    /// The nesting depth: 0 for `i32`, 1 for `List<i32>`.
    pub(crate) nesting: usize,
    /// A hash of the const arguments, the array lengths, and the `impl` return types in it; 0 when it has none.
    values: u64,
}

/// Measures types, each struct, enum, and function type once: a type can hold the same one in many places.
struct Measure<'g> {
    globals: &'g Globals,
    adts: tir::FxHashMap<(bool, usize), usize>,
    sigs: tir::FxHashMap<usize, usize>,
    values: u64,
}

impl Measure<'_> {
    fn note(&mut self, value: impl std::hash::Hash) {
        let mut h = std::hash::DefaultHasher::new();
        (self.values, value).hash(&mut h);
        self.values = h.finish().max(1);
    }

    fn deepest<'a>(&mut self, types: impl IntoIterator<Item = &'a Ty>) -> usize {
        types.into_iter().map(|t| self.nesting(t)).max().unwrap_or(0)
    }

    fn nesting(&mut self, ty: &Ty) -> usize {
        match ty {
            Ty::Ref { inner, .. } | Ty::Slice(inner) | Ty::CPtr(inner) => 1 + self.nesting(inner),
            Ty::Array(inner, len) => {
                self.note(len);
                1 + self.nesting(inner)
            }
            Ty::Heap(inner, alloc) => 1 + self.deepest(std::iter::once(&**inner).chain(alloc.allocator_ty())),
            Ty::Tuple(types) => 1 + self.deepest(types),
            Ty::Fn { sig, .. } => {
                let key = std::sync::Arc::as_ptr(sig).addr();
                if let Some(&known) = self.sigs.get(&key) {
                    return known;
                }
                let nesting = 1 + self.deepest(sig.params.iter().chain([&*sig.ret]));
                self.sigs.insert(key, nesting);
                nesting
            }
            Ty::Any(any) => 1 + self.deepest(&any.args),
            Ty::Projection { self_ty, args, .. } => 1 + self.deepest(args.iter().chain([&**self_ty])),
            Ty::TryFromError { self_ty: a, source: b } | Ty::FieldOf { base: a, name: b } => {
                1 + self.deepest([&**a, &**b])
            }
            Ty::Const(value) => {
                self.note(value);
                0
            }
            Ty::ConstStr(value) => {
                self.note(value);
                0
            }
            Ty::Struct(_) | Ty::Enum(_) => {
                let globals = self.globals;
                let Some(key) = adt_key(ty) else { return 0 };
                if let Some(&known) = self.adts.get(&key) {
                    return known;
                }
                let nesting = match globals.adt_origin.get(&key) {
                    Some((_, args)) => 1 + self.deepest(args),
                    None => {
                        // Each instance of a function that returns `impl Interface` has a return type of its own.
                        if globals.opaque_of(ty).is_some() {
                            self.note(key.1);
                        }
                        0
                    }
                };
                self.adts.insert(key, nesting);
                nesting
            }
            _ => 0,
        }
    }
}

impl Globals {
    /// How large `types` are together.
    pub(crate) fn type_size<'a>(&self, types: impl IntoIterator<Item = &'a Ty>) -> TypeSize {
        let mut measure = Measure { globals: self, adts: Default::default(), sigs: Default::default(), values: 0 };
        let nesting = measure.deepest(types);
        TypeSize { nesting, values: measure.values }
    }

    /// Says that the instance `link` asked for the requests made since the last call; `None` is code that is not
    /// generic. Everything that resolves or checks one item calls it after the item.
    pub(crate) fn claim_requests(&self, link: Option<usize>) {
        self.requesters.borrow_mut().resize(self.requests.borrow().len(), link);
    }
}

/// The name of an instance, shortened in the middle: a recursion that grows has names without end.
fn shorten(name: &str) -> String {
    const START: usize = 48;
    const END: usize = 12;
    let count = name.chars().count();
    if count <= START + END + 3 {
        return name.to_string();
    }
    let start: String = name.chars().take(START).collect();
    let end: String = name.chars().skip(count - END).collect();
    format!("{start}...{end}")
}
