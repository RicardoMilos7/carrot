//! `use` items. A use path names a module (`use math`, `use geometry.shapes as sh`, `use lib`) or an item of a
//! module (`use math.add`, `use lib.{visible, Gadget}`). Imports are copied into the importing module's namespace,
//! and importing a package-private item from another package is E0150.

use crate::session::Sema;
use carrot_diag::{Code, Diagnostics};
use carrot_syntax::ast;
use std::collections::{HashMap, hash_map::Entry};

/// The syntactic names a public root import can supply. Even a module import can later turn
/// out to be an item, so count both shapes until resolution establishes the actual bindings.
fn reexport_names(u: &ast::UseDecl) -> impl Iterator<Item = &str> {
    u.items
        .iter()
        .chain(u.items.is_empty().then(|| u.alias.as_ref().or_else(|| u.path.last())).flatten())
        .map(|ident| ident.name.as_str())
}

fn finish_reexports<'a>(pending: &mut HashMap<(usize, &'a str), usize>, module: usize, u: &'a ast::UseDecl) {
    for name in reexport_names(u) {
        let key = (module, name);
        let count = pending.get_mut(&key).expect("pending root import");
        *count -= 1;
        if *count == 0 {
            pending.remove(&key);
        }
    }
}

impl Sema<'_> {
    pub(crate) fn resolve_imports(&mut self, diags: &mut Diagnostics) {
        // A `use` may import a name another package's root module re-exports, and that may come later in module order. Resolve
        // the uses that can be resolved now, repeatedly, and only report the ones that never become ready.
        let mut pending: Vec<(usize, usize)> = self
            .module_asts
            .iter()
            .enumerate()
            .skip(self.start.module)
            .flat_map(|(module, ast)| (0..ast.uses.len()).map(move |index| (module, index)))
            .collect();
        // A grouped import prefers an exported item to a same-named submodule. Root-module uses can
        // supply that item later in this loop, so record the names still potentially being re-exported
        // rather than binding a submodule merely because its file is already indexed.
        let mut pending_exports: HashMap<(usize, &str), usize> = HashMap::new();
        for &(module, index) in &pending {
            let u = &self.module_asts[module].uses[index];
            if self.can_reexport(module, u) {
                for name in reexport_names(u) {
                    *pending_exports.entry((module, name)).or_default() += 1;
                }
            }
        }
        while !pending.is_empty() {
            let mut next = Vec::new();
            let mut progress = false;
            for (module, index) in pending {
                let u = &self.module_asts[module].uses[index];
                if self.use_ready(module, u, &pending_exports) {
                    self.resolve_use(module, u, diags);
                    if self.can_reexport(module, u) {
                        finish_reexports(&mut pending_exports, module, u);
                    }
                    progress = true;
                } else {
                    next.push((module, index));
                }
            }
            if !progress {
                // A potential re-export may itself depend on a grouped module import. Only after
                // reaching the item-first fixed point can a real module fallback break that cycle.
                // Resume the normal pass immediately so newly exported names win subsequent lookups.
                if let Some(at) = next.iter().position(|&(module, index)| {
                    self.use_ready(module, &self.module_asts[module].uses[index], &HashMap::new())
                }) {
                    let (module, index) = next.remove(at);
                    let u = &self.module_asts[module].uses[index];
                    self.resolve_use(module, u, diags);
                    if self.can_reexport(module, u) {
                        finish_reexports(&mut pending_exports, module, u);
                    }
                } else {
                    // Nothing became ready: resolve what is left so its error is reported once.
                    for (module, index) in next {
                        let u = &self.module_asts[module].uses[index];
                        self.resolve_use(module, u, diags);
                    }
                    break;
                }
            }
            pending = next;
        }
    }

    fn can_reexport(&self, module: usize, u: &ast::UseDecl) -> bool {
        !u.is_priv && self.globals.packages[self.globals.package_of(module)].root_module == Some(module)
    }

    /// Whether every name a `use` needs is already bound. A chain of re-exports is resolved from its far end inward.
    fn use_ready(&self, module: usize, u: &ast::UseDecl, pending_exports: &HashMap<(usize, &str), usize>) -> bool {
        let names: Vec<String> = u.path.iter().map(|i| i.name.clone()).collect();
        if !u.items.is_empty() {
            let target = self.globals.resolve_module_path(module, &names);
            return u.items.iter().all(|item| {
                if let Some(target) = target {
                    if self.item_exported(target, &item.name) {
                        return true;
                    }
                    if pending_exports.contains_key(&(target, item.name.as_str())) {
                        return false;
                    }
                }
                let mut path = names.clone();
                path.push(item.name.clone());
                self.globals.resolve_module_path(module, &path).is_some()
            });
        }
        if self.globals.resolve_module_path(module, &names).is_some() {
            return true;
        }
        if names.len() > 1
            && let Some(target) = self.globals.resolve_module_path(module, &names[..names.len() - 1])
        {
            let item = &names[names.len() - 1];
            return self.item_exported(target, item);
        }
        false
    }

    fn item_exported(&self, module: usize, name: &str) -> bool {
        self.globals.exported_value(module, name).is_some()
            || self.globals.exported_type(module, name).is_some()
            || self.globals.exported_iface(module, name).is_some()
            || self.globals.exported_extension(module, name).is_some()
            || self.globals.exported_annotation(module, name).is_some()
    }

    fn resolve_use(&mut self, module: usize, u: &ast::UseDecl, diags: &mut Diagnostics) {
        let names: Vec<String> = u.path.iter().map(|i| i.name.clone()).collect();
        // A package's root module re-exports what it imports, unless the import is `priv use` (issue #79).
        let reexport = self.can_reexport(module, u);

        // `use path.{a, b}`: resolve each entry as its corresponding individual import.
        // This also allows grouping submodules of rootless packages such as std.
        if !u.items.is_empty() {
            let target = self.globals.resolve_module_path(module, &names);
            // Retain the single actionable package-loading diagnostic for an unavailable dependency.
            if target.is_none()
                && !self.globals.packages[self.globals.package_of(module)].deps.contains_key(&names[0])
                && !u.items.iter().any(|item| {
                    let mut path = names.clone();
                    path.push(item.name.clone());
                    self.globals.resolve_module_path(module, &path).is_some()
                })
            {
                self.unknown_module(module, &names, u.span, diags);
                return;
            }
            for item in &u.items {
                let mut path = names.clone();
                path.push(item.name.clone());
                // Preserve grouped item lookup, even when a sibling module has the same name.
                if let Some(target) = target
                    && self.item_exported(target, &item.name)
                {
                    self.import_item(module, target, item, reexport, diags);
                } else if let Some(submodule) = self.globals.resolve_module_path(module, &path) {
                    self.bind_module(module, item.clone(), submodule, reexport, item.span, diags);
                } else if let Some(target) = target {
                    self.import_item(module, target, item, reexport, diags);
                } else {
                    self.unknown_module(module, &path, item.span, diags);
                }
            }
            return;
        }

        // `use path`: a module, or the last segment of the path is an item.
        if let Some(target) = self.globals.resolve_module_path(module, &names) {
            let name = u.alias.clone().unwrap_or_else(|| u.path.last().expect("a use path is not empty").clone());
            self.bind_module(module, name, target, reexport, u.span, diags);
            return;
        }
        if names.len() > 1
            && let Some(target) = self.globals.resolve_module_path(module, &names[..names.len() - 1])
        {
            let item = u.path.last().expect("checked above");
            let name = u.alias.clone().unwrap_or_else(|| item.clone());
            self.import_item_as(module, target, item, name, reexport, diags);
            return;
        }
        // A dependency without a `src/lib.ct` or `src/<name>.ct` cannot be imported as a whole.
        if names.len() == 1
            && let Some(&dep) = self.globals.packages[self.globals.package_of(module)].deps.get(&names[0])
            && self.globals.packages[dep].root_module.is_none()
        {
            diags.error(
                Code::UNKNOWN_NAME,
                u.span,
                if names[0] == "lib" {
                    "package `lib` has no root module; add `src/lib.ct`".to_string()
                } else {
                    format!("package `{}` has no root module; add `src/{}.ct` (or `src/lib.ct`)", names[0], names[0])
                },
            );
            return;
        }
        self.unknown_module(module, &names, u.span, diags);
    }

    /// `unknown module`. When its first name is an official package the importing package does not load, the error
    /// says how to load it (`spec/packages.md`, PKG18).
    fn unknown_module(&self, module: usize, names: &[String], span: carrot_diag::Span, diags: &mut Diagnostics) {
        let error = diags.error(Code::UNKNOWN_NAME, span, format!("unknown module `{}`", names.join(".")));
        if self.globals.packages[self.globals.package_of(module)].official.contains(&names[0]) {
            let name = &names[0];
            error.help(format!(
                "`{name}` is an official package: `use {name}` in a hand-written file of this package loads it for \
                 the whole package (a generated module cannot load it on its own)"
            ));
        }
    }

    /// Binds `name` to the module `target` in `module`. A re-export also makes the alias a module of `module` that
    /// another package can reach as a qualified path (issue #79). The `use` also brings the
    /// extensions of `target` (EX2), which [`Sema::import_module_extensions`] copies once every `use` is resolved.
    fn bind_module(
        &mut self,
        module: usize,
        name: ast::Ident,
        target: usize,
        reexport: bool,
        span: carrot_diag::Span,
        diags: &mut Diagnostics,
    ) {
        if let Some(&previous) = self.globals.modules[module].modules.get(&name.name) {
            if previous != target {
                diags.error(Code::DUPLICATE_NAME, name.span, format!("`{}` is imported more than once", name.name));
            }
            return;
        }
        if self.globals.modules[module].values.contains_key(&name.name)
            || self.globals.modules[module].types.contains_key(&name.name)
        {
            diags.error(
                Code::DUPLICATE_NAME,
                name.span,
                format!("`{}` is imported here and also defined in this module", name.name),
            );
            return;
        }
        if reexport {
            self.globals.modules[module].reexported_modules.insert(name.name.clone());
        }
        self.globals.modules[module].modules.insert(name.name, target);
        self.globals.modules[module].module_imports.push((target, span));
    }

    /// Brings the extensions of every module that a module imports whole (`use text`), once every `use` is
    /// resolved, so that a re-export inside `text` is already in place (`spec/extensions.md`, EX2). The extensions
    /// `text` declares and re-exports come along; a `priv` extension of another package does not, and that is not
    /// an error.
    pub(crate) fn import_module_extensions(&mut self, diags: &mut Diagnostics) {
        for module in self.start.module..self.globals.modules.len() {
            let imports = self.globals.modules[module].module_imports.clone();
            for (target, span) in imports {
                let mut names: Vec<String> = self.globals.modules[target]
                    .extension_priv
                    .keys()
                    .chain(self.globals.modules[target].reexported_extensions.iter())
                    .cloned()
                    .collect();
                names.sort();
                names.dedup();
                let other_package = self.globals.package_of(module) != self.globals.package_of(target);
                for name in names {
                    let private = self.globals.modules[target].extension_priv.get(&name).copied().unwrap_or(false);
                    if other_package && private {
                        continue;
                    }
                    if let Some(ids) = self.globals.exported_extension(target, &name) {
                        self.add_extensions(module, &name, ids, span, diags);
                    }
                }
            }
        }
    }

    /// Brings the extension declarations `ids` into `module` under the method name `name` (`spec/extensions.md`,
    /// EX2 and EX5). Bringing the same declarations again is not a collision. Different declarations under one name
    /// are E0007 at `span`, the `use` that brings the second one.
    fn add_extensions(
        &mut self,
        module: usize,
        name: &str,
        ids: Vec<usize>,
        span: carrot_diag::Span,
        diags: &mut Diagnostics,
    ) {
        match self.globals.modules[module].extensions.get(name) {
            Some(existing) if *existing == ids => {}
            Some(_) => {
                diags.error(
                    Code::DUPLICATE_NAME,
                    span,
                    format!(
                        "`{name}` is defined more than once: this module already has an extension method of that name"
                    ),
                );
            }
            None => {
                self.globals.modules[module].extensions.insert(name.to_string(), ids);
            }
        }
    }

    /// Imports one item, keeping its name.
    fn import_item(
        &mut self,
        module: usize,
        target: usize,
        item: &ast::Ident,
        reexport: bool,
        diags: &mut Diagnostics,
    ) {
        self.import_item_as(module, target, item, item.clone(), reexport, diags);
    }

    /// Imports one item under `name`, which may be an alias.
    fn import_item_as(
        &mut self,
        module: usize,
        target: usize,
        item: &ast::Ident,
        name: ast::Ident,
        reexport: bool,
        diags: &mut Diagnostics,
    ) {
        let info = &self.globals.modules[target];
        // Only names the target module declares can be imported: a module's own imports are private to it.
        let value = self.globals.exported_value(target, &item.name);
        let type_name = self.globals.exported_type(target, &item.name);
        let iface = self.globals.exported_iface(target, &item.name);
        // An extension is imported by its method name; every declaration with that name comes along.
        let extensions = self.globals.exported_extension(target, &item.name);
        // An annotation is imported by its name, together with anything else of that name (`spec/reflection.md`,
        // RFL16).
        let annotation = self.globals.exported_annotation(target, &item.name);
        if value.is_none() && type_name.is_none() && iface.is_none() && extensions.is_none() && annotation.is_none() {
            let module_name = self.globals.module_display(target);
            let exported = info
                .values
                .keys()
                .filter(|k| self.globals.exported_value(target, k).is_some())
                .chain(info.types.keys().filter(|k| self.globals.exported_type(target, k).is_some()))
                .chain(info.ifaces.keys().filter(|k| self.globals.exported_iface(target, k).is_some()))
                .chain(info.extensions.keys().filter(|k| self.globals.exported_extension(target, k).is_some()))
                .chain(info.annotations.keys().filter(|k| self.globals.exported_annotation(target, k).is_some()))
                .map(String::as_str);
            let candidates = crate::fncx::suggest::closest_names(&item.name, exported);
            let d = diags.error(
                Code::UNKNOWN_NAME,
                item.span,
                format!("module `{module_name}` has no item `{}`", item.name),
            );
            d.label(item.span, format!("not exported by `{module_name}`"));
            if let [only] = candidates.as_slice() {
                d.suggest_with(
                    item.span,
                    format!("did you mean `{only}`?"),
                    only,
                    carrot_diag::Applicability::MaybeIncorrect,
                );
            } else if !candidates.is_empty() {
                let list: Vec<String> = candidates.iter().map(|n| format!("`{n}`")).collect();
                d.help(format!("similarly named items in `{module_name}`: {}", list.join(", ")));
            }
            return;
        }
        // `priv` is package-private: another package may not name the item at all.
        if self.globals.package_of(target) != self.globals.package_of(module) {
            let private = info.value_priv.get(&item.name).copied().unwrap_or(false)
                || info.type_priv.get(&item.name).copied().unwrap_or(false)
                || info.iface_priv.get(&item.name).copied().unwrap_or(false)
                || info.extension_priv.get(&item.name).copied().unwrap_or(false)
                || info.annotation_priv.get(&item.name).copied().unwrap_or(false);
            if private {
                diags.error(
                    Code::PRIVATE_ITEM,
                    item.span,
                    format!(
                        "`{}` is `priv` in package `{}`",
                        item.name,
                        self.globals.packages[self.globals.package_of(target)].name
                    ),
                );
            }
        }
        // A re-export does not widen a package-private item beyond its package: the root keeps it to itself.
        let declared_private = info.value_priv.get(&item.name).copied().unwrap_or(false)
            || info.type_priv.get(&item.name).copied().unwrap_or(false)
            || info.iface_priv.get(&item.name).copied().unwrap_or(false)
            || info.extension_priv.get(&item.name).copied().unwrap_or(false)
            || info.annotation_priv.get(&item.name).copied().unwrap_or(false);
        let reexport = reexport && !declared_private;
        let has_value = value.is_some();
        let has_type = type_name.is_some();
        let has_iface = iface.is_some();
        let name_text = name.name.clone();
        let mut duplicate = false;
        if let Some(value) = value {
            match self.globals.modules[module].values.entry(name_text.clone()) {
                Entry::Occupied(_) => duplicate = true,
                Entry::Vacant(slot) => {
                    slot.insert(value);
                }
            }
        }
        if let Some(type_name) = type_name {
            match self.globals.modules[module].types.entry(name_text.clone()) {
                Entry::Occupied(_) => duplicate = true,
                Entry::Vacant(slot) => {
                    slot.insert(type_name);
                }
            }
        }
        if let Some(iface) = iface {
            match self.globals.modules[module].ifaces.entry(name_text.clone()) {
                Entry::Occupied(_) => duplicate = true,
                Entry::Vacant(slot) => {
                    slot.insert(iface);
                }
            }
        }
        let mut has_extensions = false;
        if let Some(extensions) = extensions {
            // The method is called by the name it is imported under, so `use text.shout as yell` makes `yell` the
            // method (`spec/extensions.md`, EX2).
            has_extensions = true;
            self.add_extensions(module, &name_text, extensions, name.span, diags);
        }
        let mut has_annotation = false;
        if let Some(annotation) = annotation {
            has_annotation = true;
            match self.globals.modules[module].annotations.entry(name_text.clone()) {
                Entry::Occupied(_) => duplicate = true,
                Entry::Vacant(slot) => {
                    slot.insert(annotation);
                }
            }
        }
        if duplicate {
            diags.error(Code::DUPLICATE_NAME, name.span, format!("`{name_text}` is defined more than once"));
        }
        if reexport {
            let module_info = &mut self.globals.modules[module];
            if has_value {
                module_info.reexported_values.insert(name_text.clone());
            }
            if has_type {
                module_info.reexported_types.insert(name_text.clone());
            }
            if has_iface {
                module_info.reexported_ifaces.insert(name_text.clone());
            }
            if has_extensions {
                module_info.reexported_extensions.insert(name_text.clone());
            }
            if has_annotation {
                module_info.reexported_annotations.insert(name_text.clone());
            }
        }
    }
}
