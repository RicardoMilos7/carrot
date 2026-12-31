//! Find private, top-level helpers named by stripped test/bench/fuzz bodies.
//!
//! This is only a way to narrow the *initial* artifact roots. Actual checked
//! production references (calls, constants, vtables and drops) must still
//! demand the corresponding bodies with build assertions. In particular we
//! never change how a production function's `assert` is typed.

use crate::globals::{Global, Globals};
use crate::session::Sema;
use carrot_syntax::ast::{self, Expr, ExprKind, FnDecl, Pattern, PatternKind};
use carrot_syntax::walk::{Visit, walk_expr, walk_pattern};
use carrot_tir::FxHashSet as Set;

/// The ordinary names a scope might bind locally. A name that is also a local
/// somewhere in a test/helper is ambiguous to this pre-check walk, so it is
/// not evidence that the stripped tests actually name a module function.
#[derive(Default)]
struct Locals(Set<String>);
impl Visit for Locals {
    fn pattern(&mut self, p: &Pattern) {
        match &p.kind {
            PatternKind::Binding { name, .. } | PatternKind::At(name, _) => {
                self.0.insert(name.name.clone());
            }
            PatternKind::Rest(Some(name))
            | PatternKind::Typed { name: Some(name), .. }
            | PatternKind::ReflectVariant { binding: Some(name), .. } => {
                self.0.insert(name.name.clone());
            }
            PatternKind::Struct(_, fields, _) => {
                self.0.extend(fields.iter().filter(|f| f.pattern.is_none()).map(|f| f.name.name.clone()));
            }
            _ => {}
        }
        walk_pattern(self, p);
    }
}

/// Source-level references to normal module functions, using the declaration
/// resolver's imports, aliases and generic identities, not globally-matched
/// strings. A qualified expression is a candidate only if its prefix resolves
/// to a module. Ordinary member calls on a local are left to semantic demand.
struct Refs<'a> {
    globals: &'a Globals,
    module: usize,
    shadow: Set<String>,
    found: Set<usize>,
}

fn path(e: &Expr, out: &mut Vec<String>) -> bool {
    match &e.kind {
        ExprKind::Name { name, args } if args.is_empty() => {
            out.push(name.name.clone());
            true
        }
        ExprKind::Field(base, name) if path(base, out) => {
            out.push(name.name.clone());
            true
        }
        _ => false,
    }
}

impl Refs<'_> {
    fn note(&mut self, value: Option<Global>) {
        match value {
            Some(Global::Func(id)) => {
                self.found.insert(id.0);
            }
            Some(Global::Generic(id)) => {
                self.found.insert(self.globals.generic_fns[id].identity.0);
            }
            _ => {}
        }
    }
}

impl Visit for Refs<'_> {
    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Name { name, .. } if !self.shadow.contains(&name.name) => {
                self.note(self.globals.value(self.module, &name.name));
            }
            ExprKind::Field(..) => {
                let mut parts = Vec::new();
                if path(e, &mut parts)
                    && let Some((name, prefix)) = parts.split_last()
                    && !prefix.first().is_some_and(|head| self.shadow.contains(head))
                    && let Some(module) = self.globals.resolve_module_path(self.module, prefix)
                {
                    self.note(self.globals.exported_value(module, name));
                }
            }
            _ => {}
        }
        walk_expr(self, e);
    }
}

fn references(globals: &Globals, module: usize, decl: &FnDecl, inherited: &Set<String>, test_side: bool) -> Set<usize> {
    let mut shadow = Locals::default();
    if test_side {
        shadow.0.extend(inherited.iter().cloned());
        for param in &decl.params {
            if let ast::ParamKind::Named { name, .. } = &param.kind {
                shadow.0.insert(name.name.clone());
            }
        }
        shadow.0.extend(decl.generics.iter().map(|g| g.name.name.clone()));
        shadow.block(&decl.body);
    }
    let mut refs = Refs { globals, module, shadow: shadow.0, found: Set::default() };
    refs.block(&decl.body);
    // Generic predicates, defaults and annotation arguments can refer to
    // functions too. The production walk deliberately ignores shadowing to
    // avoid accidentally omitting a symbolic production dependency.
    for pred in &decl.preds {
        refs.expr(pred);
    }
    for param in &decl.params {
        if let Some(default) = &param.default {
            refs.expr(default);
        }
        for annotation in &param.annotations {
            for arg in &annotation.args {
                refs.expr(&arg.expr);
            }
        }
    }
    for annotation in &decl.annotations {
        for arg in &annotation.args {
            refs.expr(&arg.expr);
        }
    }
    refs.found
}

fn group_references(
    globals: &Globals,
    module: usize,
    group: &ast::TestGroupDecl,
    inherited: &Set<String>,
    out: &mut Set<usize>,
) {
    let mut shadow = inherited.clone();
    for item in &group.items {
        if let ast::Item::Fn(f) = item {
            shadow.insert(f.name.name.clone());
        }
    }
    for item in &group.items {
        let f = match item {
            ast::Item::Fn(f) => Some(f),
            ast::Item::Extension(ext) => Some(&ext.func),
            ast::Item::ExternFn(ext) => Some(&ext.decl),
            _ => None,
        };
        if let Some(f) = f {
            out.extend(references(globals, module, f, &shadow, true));
        }
    }
    for test in &group.tests {
        out.extend(references(globals, module, &test.body_func, &shadow, true));
    }
    for child in &group.groups {
        group_references(globals, module, child, &shadow, out);
    }
}

/// The test-only candidates that need not be checked eagerly in a native
/// library artifact or `check --lib --no-tests`. All other private functions,
/// including unused production functions, retain the usual eager check. This
/// intentionally does not try to classify inherent/extension methods,
/// generated declarations, or test-local references we cannot resolve.
impl Sema<'_> {
    pub(crate) fn library_test_helper_candidates(&self) -> Set<usize> {
        if self.mode != crate::EntryMode::LibraryArtifact {
            return Set::default();
        }
        let empty = Set::default();
        let mut seeds = Set::default();
        for (module, file) in self.module_asts.iter().enumerate() {
            if !self.is_own_module(module) {
                continue;
            }
            for item in &file.items {
                if let ast::Item::Fn(f) = item
                    && f.is_priv
                    && f.annotations.iter().any(|a| {
                        matches!(
                            a.name.name.as_str(),
                            "before_all" | "after_all" | "before_each" | "after_each" | "fixture"
                        )
                    })
                    && let Some(Global::Func(id)) = self.globals.value(module, &f.name.name)
                {
                    seeds.insert(id.0);
                }
            }
            for test in &file.tests {
                seeds.extend(references(&self.globals, module, &test.body_func, &empty, true));
            }
            for group in &file.groups {
                group_references(&self.globals, module, group, &empty, &mut seeds);
            }
            for bench in &file.benches {
                seeds.extend(references(&self.globals, module, &bench.func, &empty, true));
            }
            for fuzz in &file.fuzzes {
                seeds.extend(references(&self.globals, module, &fuzz.func, &empty, true));
            }
        }
        let mut todo: Vec<_> = seeds.into_iter().collect();
        let mut candidates = Set::default();
        while let Some(i) = todo.pop() {
            let item = &self.fn_items[i];
            if !self.is_own_module(item.module)
                || !item.decl.is_priv
                || item.is_exported
                || item.self_ty.is_some()
                || item.decl.is_generated()
                || !item.decl.has_body
                || !candidates.insert(i)
            {
                continue;
            }
            todo.extend(references(&self.globals, item.module, item.decl, &empty, true));
        }
        if candidates.is_empty() {
            return candidates;
        }

        // Symbolic generic bodies use placeholder call IDs, so the ordinary
        // semantic demand graph cannot see every potential private callee.
        // Keep any candidate named by a production symbolic declaration, then
        // its source-level dependency chain, in the initial check roots.
        let mut production = Vec::new();
        for i in self.start.func..self.fn_items.len() {
            let item = &self.fn_items[i];
            if self.is_own_module(item.module) && item.symbolic && !candidates.contains(&i) {
                production.extend(references(&self.globals, item.module, item.decl, &empty, false));
            }
        }
        while let Some(i) = production.pop() {
            if candidates.remove(&i) {
                let item = &self.fn_items[i];
                production.extend(references(&self.globals, item.module, item.decl, &empty, false));
            }
        }
        candidates
    }
}
